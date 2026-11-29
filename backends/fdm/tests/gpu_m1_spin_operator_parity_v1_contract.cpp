#include "fullmag_fdm.h"
#include "../gpu/cuda/transport/spin/sparse_solver.hpp"

#include <fullmag/fdm/cpu/charge_transport_v1.hpp>
#include <fullmag/fdm/cpu/spin_transport_v1.hpp>

#include <cuda_runtime_api.h>

#include <algorithm>
#include <array>
#include <cmath>
#include <chrono>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <limits>
#include <mutex>
#include <stdexcept>
#include <string>
#include <thread>
#include <tuple>
#include <utility>
#include <vector>

namespace charge = fullmag::fdm::cpu::transport::v1;
namespace spin = fullmag::fdm::cpu::transport::spin::v1;

extern "C" uint32_t fullmag_fdm_gpu_transport_test_spin_workspace_bytes_v1(
    fullmag_fdm_gpu_transport_context_handle_v1, uint64_t *);
extern "C" uint32_t fullmag_fdm_gpu_transport_test_spin_audit_v1(
    fullmag_fdm_gpu_transport_context_handle_v1,
    uint64_t *, uint64_t *, uint64_t *, uint64_t *, uint64_t *, uint64_t *,
    uint32_t *, uint8_t[32], uint64_t *, uint64_t *);
extern "C" uint32_t fullmag_fdm_gpu_transport_test_fail_llg_stage_v1(
    fullmag_fdm_gpu_transport_context_handle_v1, uint64_t, uint64_t);
extern "C" uint32_t fullmag_fdm_gpu_transport_test_set_llg_completion_fault_v1(
    fullmag_fdm_gpu_transport_context_handle_v1, uint32_t);
extern "C" uint32_t fullmag_fdm_gpu_transport_test_llg_hold_state_v1(
    fullmag_fdm_gpu_transport_context_handle_v1, uint32_t *);
extern "C" uint32_t fullmag_fdm_gpu_transport_test_release_llg_hold_v1(
    fullmag_fdm_gpu_transport_context_handle_v1);
extern "C" uint32_t fullmag_fdm_gpu_transport_test_retry_llg_drain_v1(
    fullmag_fdm_gpu_transport_context_handle_v1);
extern "C" uint32_t fullmag_fdm_gpu_transport_test_spin_solve_barrier_v1(uint32_t);
extern "C" int fullmag_fdm_test_force_gpu_transport_adaptive_retry(
    fullmag_fdm_backend *);
extern "C" uint32_t fullmag_fdm_gpu_transport_test_retry_reset_audit_v1(
    fullmag_fdm_gpu_transport_context_handle_v1, uint64_t *, uint64_t *);
extern "C" uint32_t fullmag_fdm_gpu_transport_test_torque_fsal_hits_v1(
    fullmag_fdm_gpu_transport_context_handle_v1, uint64_t *);
extern "C" uint32_t
fullmag_fdm_gpu_transport_test_accept_zero_charge_snapshot_v1(
    fullmag_fdm_gpu_transport_context_handle_v1,
    fullmag_fdm_gpu_charge_snapshot_info_v1 *);

namespace {

constexpr uint64_t kCharge = FULLMAG_FDM_GPU_TRANSPORT_FEATURE_M1_CHARGE;
constexpr uint64_t kSpin = FULLMAG_FDM_GPU_TRANSPORT_FEATURE_STEADY_SPIN;
constexpr uint64_t kChargeSpin = kCharge | kSpin;
constexpr uint64_t kReadback = FULLMAG_FDM_GPU_TRANSPORT_FEATURE_ARTIFACT_READBACK;
constexpr uint64_t kCheckpoint = FULLMAG_FDM_GPU_TRANSPORT_FEATURE_CHECKPOINT_V1;
constexpr double kRelativeTolerance = 2.0e-8;
constexpr double kAbsolutePotentialTolerance = 2.0e-11;
constexpr double kAbsoluteFluxTolerance = 2.0e-7;
constexpr double kAbsoluteTorqueTolerance = 2.0e-3;
constexpr uint32_t kFaultKernelLaunch = 1;
constexpr uint32_t kFaultEventRecord = 2;
constexpr uint32_t kFaultEventSync = 3;
constexpr uint32_t kFaultHoldInFlight = 4;
constexpr uint32_t kFaultPrimaryAndFallbackDrain = 5;

template <typename T> void init_record(T &record, uint64_t features = 0) {
    std::memset(&record, 0, sizeof(record));
    record.abi_version = FULLMAG_FDM_GPU_TRANSPORT_ABI_V1;
    record.struct_version = 1;
    record.struct_size = sizeof(record);
    record.required_features = features;
}

[[noreturn]] void fail(const std::string &message) {
    throw std::runtime_error(message);
}

void require(bool condition, const std::string &message) {
    if (!condition) fail(message);
}

fullmag_fdm_execution_receipt_v2 query_execution_receipt(
    fullmag_fdm_backend *backend,
    const std::string &scenario)
{
    fullmag_fdm_execution_receipt_v2 receipt{};
    receipt.abi_version = FULLMAG_FDM_EXECUTION_RECEIPT_ABI_V2;
    receipt.struct_size = sizeof(receipt);
    require(fullmag_fdm_backend_execution_receipt_v2(backend, &receipt) ==
                FULLMAG_FDM_OK,
            scenario + ": execution receipt query failed");
    return receipt;
}

uint64_t latest_telemetry_cursor(
    fullmag_fdm_gpu_transport_context_handle_v1 context)
{
    std::array<fullmag_fdm_gpu_transport_telemetry_v1, 128> records{};
    uint64_t count = 0;
    require(fullmag_fdm_gpu_transport_query_telemetry_v1(
                context, 0, records.data(), records.size(), &count) ==
                FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK,
            "transport telemetry cursor query failed");
    return count == 0 ? 0 : records[count - 1].audit_sequence;
}

void require_llg_stage_transfer_audit(
    const std::string &scenario,
    fullmag_fdm_gpu_transport_context_handle_v1 context,
    uint64_t cursor,
    uint64_t cell_count,
    uint64_t expected_stages)
{
    std::array<fullmag_fdm_gpu_transport_telemetry_v1, 64> records{};
    uint64_t count = 0;
    require(fullmag_fdm_gpu_transport_query_telemetry_v1(
                context, cursor, records.data(), records.size(), &count) ==
                FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK,
            scenario + ": LLG stage telemetry query failed");
    uint64_t static_upload_count = 0;
    std::array<uint64_t, 4> reason_counts{};
    for (uint64_t index = 0; index < count; ++index) {
        const auto &record = records[index];
        if (record.reason == FULLMAG_FDM_GPU_TRANSPORT_TELEMETRY_REASON_STATIC_UPLOAD_H2D) {
            ++static_upload_count;
            require(record.status == FULLMAG_FDM_GPU_TRANSPORT_TELEMETRY_STATUS_SUCCESS &&
                    record.direction == FULLMAG_FDM_GPU_TRANSPORT_TELEMETRY_DIRECTION_H2D &&
                    record.attempt_id == 0 && record.stage_id == 0 &&
                    record.bytes >= (cell_count + 1) * sizeof(uint64_t) && record.count > 0,
                    scenario + ": invalid sparse setup upload");
            continue;
        }
        require(record.status ==
                    FULLMAG_FDM_GPU_TRANSPORT_TELEMETRY_STATUS_SUCCESS &&
                    record.attempt_id == 1 && record.stage_id >= 1 &&
                    record.stage_id <= expected_stages &&
                    (record.reason ==
                         FULLMAG_FDM_GPU_TRANSPORT_TELEMETRY_REASON_SOLVED_TRANSPORT_RHS ||
                     (record.event_flags &
                      FULLMAG_FDM_GPU_TRANSPORT_TELEMETRY_EVENT_PROVISIONAL) != 0),
                scenario + ": LLG stage audit identity/status drifted");
        switch (record.reason) {
        case FULLMAG_FDM_GPU_TRANSPORT_TELEMETRY_REASON_SCALAR_REDUCTION_D2H:
            ++reason_counts[0];
            require(record.direction ==
                        FULLMAG_FDM_GPU_TRANSPORT_TELEMETRY_DIRECTION_D2H &&
                        record.bytes > 0 && record.bytes <= 4096 &&
                        record.count > 0,
                    scenario + ": invalid bounded D2H scalar reduction");
            break;
        case FULLMAG_FDM_GPU_TRANSPORT_TELEMETRY_REASON_STREAM_SYNCHRONIZE:
            ++reason_counts[1];
            require(record.direction ==
                        FULLMAG_FDM_GPU_TRANSPORT_TELEMETRY_DIRECTION_DEVICE_INTERNAL &&
                        record.bytes == 0 && record.count > 0,
                    scenario + ": invalid local stream synchronization audit");
            break;
        case FULLMAG_FDM_GPU_TRANSPORT_TELEMETRY_REASON_SOLVE_STATE_D2D: {
            ++reason_counts[2];
            const bool endpoint = record.stage_id == expected_stages;
            require(record.direction ==
                        FULLMAG_FDM_GPU_TRANSPORT_TELEMETRY_DIRECTION_D2D &&
                        record.bytes == (endpoint ? 12 : 3) * cell_count * sizeof(double) &&
                        record.count >= 3,
                    scenario + ": invalid magnetization staging or endpoint retention");
            break;
        }
        case FULLMAG_FDM_GPU_TRANSPORT_TELEMETRY_REASON_SOLVED_TRANSPORT_RHS:
            ++reason_counts[3];
            require(record.direction ==
                        FULLMAG_FDM_GPU_TRANSPORT_TELEMETRY_DIRECTION_DEVICE_INTERNAL &&
                        record.bytes == 0 && record.count == 1 &&
                        record.event_flags == 0,
                    scenario + ": invalid solved-transport RHS provenance");
            break;
        default:
            fail(scenario +
                 ": forbidden field, artifact, or checkpoint transfer entered the LLG hot loop");
        }
    }
    require(static_upload_count <= 1 && count == 4 * expected_stages + static_upload_count,
            scenario + ": LLG stage transfer audit has the wrong record count");
    for (uint64_t reason_count : reason_counts) {
        require(reason_count == expected_stages,
                scenario + ": LLG stage audit is missing a required transfer class");
    }
}

void require_close(double actual, double expected, double absolute_tolerance,
                   const std::string &what) {
    const double tolerance =
        absolute_tolerance + kRelativeTolerance * std::max(std::abs(actual), std::abs(expected));
    if (!std::isfinite(actual) || !std::isfinite(expected) ||
        std::abs(actual - expected) > tolerance) {
        char values[256]{};
        std::snprintf(values, sizeof(values),
                      ": expected %.17e, got %.17e, difference %.17e, tolerance %.17e",
                      expected, actual, actual - expected, tolerance);
        fail(what + values);
    }
}

struct InterfaceSpec {
    uint32_t kind = FULLMAG_FDM_GPU_TRANSPORT_SPIN_INTERFACE_TRANSPARENT;
    uint32_t axis = 0;
    uint64_t negative_cell = 0;
    uint64_t positive_cell = 0;
    uint64_t from_cell = 0;
    uint64_t to_cell = 0;
    double g_up = 0.0;
    double g_down = 0.0;
    double g_r = 0.0;
    double g_i = 0.0;
    std::array<double, 3> magnetization{0.0, 0.0, 1.0};
    uint64_t source_id = 0;
    uint64_t topology_id = 0;
};

struct Scenario {
    std::string name;
    uint64_t nx = 1;
    uint64_t ny = 1;
    uint64_t nz = 1;
    double dx = 1.0e-9;
    double dy = 1.0e-9;
    double dz = 1.0e-9;
    double left_voltage = 0.0;
    double right_voltage = 0.0;
    std::array<double, 3> left_spin_potential{};
    bool left_spin_specified = false;
    bool right_spin_sink = false;
    double conductivity = 5.0e6;
    double spin_conductivity = 4.0e6;
    double polarization = 0.0;
    double spin_hall_angle = 0.0;
    double spin_flip = 8.0e-9;
    double exchange = 0.0;
    double dephasing = 0.0;
    std::array<double, 3> magnetization{0.0, 0.0, 1.0};
    std::vector<uint32_t> region_ids;
    std::vector<uint8_t> torque_targets;
    std::vector<InterfaceSpec> interfaces;
};

uint64_t cells(const Scenario &scenario) {
    return scenario.nx * scenario.ny * scenario.nz;
}

uint64_t cell_index(const Scenario &scenario, uint64_t x, uint64_t y, uint64_t z) {
    return x + scenario.nx * (y + scenario.ny * z);
}

uint64_t face_index(const Scenario &scenario, uint32_t axis, uint64_t plane,
                    uint64_t x, uint64_t y, uint64_t z) {
    if (axis == 0) return plane + (scenario.nx + 1) * (y + scenario.ny * z);
    if (axis == 1) return x + scenario.nx * (plane + (scenario.ny + 1) * z);
    return x + scenario.nx * (y + scenario.ny * plane);
}

uint64_t face_count(const Scenario &scenario, uint32_t axis) {
    if (axis == 0) return (scenario.nx + 1) * scenario.ny * scenario.nz;
    if (axis == 1) return scenario.nx * (scenario.ny + 1) * scenario.nz;
    return scenario.nx * scenario.ny * (scenario.nz + 1);
}

double face_area(const Scenario &scenario, uint32_t axis) {
    if (axis == 0) return scenario.dy * scenario.dz;
    if (axis == 1) return scenario.dx * scenario.dz;
    return scenario.dx * scenario.dy;
}

fullmag_fdm_gpu_transport_buffer_view_v1 host_view(const void *data, uint64_t count,
                                                    uint64_t stride) {
    fullmag_fdm_gpu_transport_buffer_view_v1 view{};
    init_record(view);
    view.address = count == 0 ? 0 : reinterpret_cast<uint64_t>(data);
    view.element_count = count;
    view.byte_stride = stride;
    view.byte_length = count * stride;
    view.element_type = FULLMAG_FDM_GPU_TRANSPORT_ELEMENT_TYPE_RAW_BYTES;
    view.pointer_space = FULLMAG_FDM_GPU_TRANSPORT_POINTER_SPACE_HOST_READ_ONLY;
    view.component_order = FULLMAG_FDM_GPU_TRANSPORT_COMPONENT_ORDER_SCALAR;
    return view;
}

fullmag_fdm_gpu_transport_buffer_view_v1 device_view(void *data, uint64_t count,
                                                      uint32_t pointer_space) {
    fullmag_fdm_gpu_transport_buffer_view_v1 view{};
    init_record(view);
    view.address = reinterpret_cast<uint64_t>(data);
    view.element_count = count;
    view.byte_stride = sizeof(double);
    view.byte_length = count * sizeof(double);
    view.element_type = FULLMAG_FDM_GPU_TRANSPORT_ELEMENT_TYPE_F64;
    view.pointer_space = pointer_space;
    view.component_order = FULLMAG_FDM_GPU_TRANSPORT_COMPONENT_ORDER_SOA_XYZ;
    return view;
}

fullmag_fdm_gpu_transport_buffer_view_v1 host_write_view(std::vector<double> &values) {
    fullmag_fdm_gpu_transport_buffer_view_v1 view{};
    init_record(view);
    view.address = reinterpret_cast<uint64_t>(values.data());
    view.element_count = values.size();
    view.byte_stride = sizeof(double);
    view.byte_length = values.size() * sizeof(double);
    view.element_type = FULLMAG_FDM_GPU_TRANSPORT_ELEMENT_TYPE_F64;
    view.pointer_space = FULLMAG_FDM_GPU_TRANSPORT_POINTER_SPACE_HOST_WRITE_ONLY;
    view.component_order = FULLMAG_FDM_GPU_TRANSPORT_COMPONENT_ORDER_SOA_XYZ;
    return view;
}

fullmag_fdm_gpu_transport_buffer_view_v1 observation_write_view(
    std::vector<fullmag_fdm_gpu_transport_spin_observation_record_v1> &values) {
    fullmag_fdm_gpu_transport_buffer_view_v1 view{};
    init_record(view);
    view.address = reinterpret_cast<uint64_t>(values.data());
    view.element_count = values.size();
    view.byte_stride = sizeof(fullmag_fdm_gpu_transport_spin_observation_record_v1);
    view.byte_length = values.size() * view.byte_stride;
    view.element_type = FULLMAG_FDM_GPU_TRANSPORT_ELEMENT_TYPE_RAW_BYTES;
    view.pointer_space = FULLMAG_FDM_GPU_TRANSPORT_POINTER_SPACE_HOST_WRITE_ONLY;
    view.component_order = FULLMAG_FDM_GPU_TRANSPORT_COMPONENT_ORDER_SCALAR;
    return view;
}

fullmag_fdm_gpu_transport_charge_face_v1 charge_face(
    const Scenario &scenario, uint32_t axis, int32_t side, uint64_t adjacent,
    uint64_t canonical_face, double value, uint64_t source_id) {
    fullmag_fdm_gpu_transport_charge_face_v1 face{};
    init_record(face, kCharge);
    face.kind = axis == 0
                    ? FULLMAG_FDM_GPU_TRANSPORT_CHARGE_BOUNDARY_VOLTAGE
                    : FULLMAG_FDM_GPU_TRANSPORT_CHARGE_BOUNDARY_INSULATING;
    face.axis = axis;
    face.side = side;
    face.outward_sign = side;
    face.adjacent_cell = adjacent;
    face.canonical_face_index = canonical_face;
    face.area = face_area(scenario, axis);
    face.value = axis == 0 ? value : 0.0;
    face.source_id = source_id;
    return face;
}

fullmag_fdm_gpu_transport_spin_boundary_face_v1 spin_face(
    const Scenario &scenario, uint32_t axis, int32_t side, uint64_t adjacent,
    uint64_t canonical_face, uint64_t source_id) {
    fullmag_fdm_gpu_transport_spin_boundary_face_v1 face{};
    init_record(face, kSpin);
    face.kind = FULLMAG_FDM_GPU_TRANSPORT_SPIN_BOUNDARY_INSULATING;
    if (axis == 0 && side < 0 && scenario.left_spin_specified) {
        face.kind = FULLMAG_FDM_GPU_TRANSPORT_SPIN_BOUNDARY_SPECIFIED_POTENTIAL;
        std::copy(scenario.left_spin_potential.begin(), scenario.left_spin_potential.end(),
                  face.potential_xyz);
    } else if (axis == 0 && side > 0 && scenario.right_spin_sink) {
        face.kind = FULLMAG_FDM_GPU_TRANSPORT_SPIN_BOUNDARY_SINK;
    }
    face.axis = axis;
    face.side = side;
    face.outward_sign = side;
    face.adjacent_cell = adjacent;
    face.canonical_face_index = canonical_face;
    face.area = face_area(scenario, axis);
    face.source_id = source_id;
    return face;
}

void append_external_faces(
    const Scenario &scenario,
    std::vector<fullmag_fdm_gpu_transport_charge_face_v1> &charge_faces,
    std::vector<fullmag_fdm_gpu_transport_spin_boundary_face_v1> &spin_faces) {
    uint64_t source_id = 100;
    for (uint32_t axis = 0; axis < 3; ++axis) {
        const uint64_t a_extent = axis == 0 ? scenario.ny : scenario.nx;
        const uint64_t b_extent = axis == 2 ? scenario.ny : scenario.nz;
        for (uint64_t b = 0; b < b_extent; ++b) {
            for (uint64_t a = 0; a < a_extent; ++a) {
                for (int32_t side : {-1, 1}) {
                    uint64_t x = axis == 0 ? (side < 0 ? 0 : scenario.nx - 1) : a;
                    uint64_t y = axis == 1 ? (side < 0 ? 0 : scenario.ny - 1)
                                            : (axis == 0 ? a : b);
                    uint64_t z = axis == 2 ? (side < 0 ? 0 : scenario.nz - 1) : b;
                    const uint64_t plane = side < 0 ? 0
                        : (axis == 0 ? scenario.nx : axis == 1 ? scenario.ny : scenario.nz);
                    const uint64_t adjacent = cell_index(scenario, x, y, z);
                    const uint64_t canonical = face_index(scenario, axis, plane, x, y, z);
                    const double value = side < 0 ? scenario.left_voltage
                                                   : scenario.right_voltage;
                    charge_faces.push_back(charge_face(
                        scenario, axis, side, adjacent, canonical, value, source_id));
                    spin_faces.push_back(spin_face(
                        scenario, axis, side, adjacent, canonical, source_id));
                    ++source_id;
                }
            }
        }
    }
}

charge::StructuredFace cpu_face(const InterfaceSpec &spec) {
    return {spec.axis, spec.negative_cell, spec.positive_cell};
}

spin::StructuredFace cpu_spin_face(const InterfaceSpec &spec) {
    return {spec.axis, spec.negative_cell, spec.positive_cell};
}

struct CpuResult {
    spin::SolveResult spin;
    std::vector<charge::ChargeInterfaceFluxObservation> charge_interfaces;
};

CpuResult solve_cpu(const Scenario &scenario) {
    charge::Problem charge_problem;
    charge_problem.grid = {static_cast<std::size_t>(scenario.nx),
                           static_cast<std::size_t>(scenario.ny),
                           static_cast<std::size_t>(scenario.nz),
                           scenario.dx, scenario.dy, scenario.dz};
    charge_problem.conductivity_s_per_m.assign(cells(scenario), scenario.conductivity);
    charge_problem.active_cells.assign(cells(scenario), 1);
    for (auto &bc : charge_problem.boundary.values) bc = charge::BoundaryCondition::insulating();
    charge_problem.boundary[charge::Face::x_min] =
        charge::BoundaryCondition::voltage(scenario.left_voltage);
    charge_problem.boundary[charge::Face::x_max] =
        charge::BoundaryCondition::voltage(scenario.right_voltage);
    for (const auto &interface : scenario.interfaces) {
        if (interface.kind == FULLMAG_FDM_GPU_TRANSPORT_SPIN_INTERFACE_MIXING_CONDUCTANCE_V2) {
            charge_problem.interfaces.push_back(charge::OrientedMixingInterface::one_way(
                cpu_face(interface), interface.from_cell, interface.to_cell,
                interface.g_up, interface.g_down));
        }
    }
    const auto charge_result = charge::solve(charge_problem);
    require(charge_result.ok(), scenario.name + ": CPU charge solve failed: " +
                                    charge_result.message);

    spin::Problem spin_problem;
    spin_problem.grid = charge_problem.grid;
    spin_problem.accepted_charge_snapshot = charge_result.solution.accepted_snapshot();
    const auto charge_interfaces =
        spin_problem.accepted_charge_snapshot->interface_fluxes();
    spin_problem.spin_conductivity_s_per_m.assign(cells(scenario), scenario.spin_conductivity);
    spin_problem.polarization.assign(cells(scenario), scenario.polarization);
    spin_problem.spin_hall_angle.assign(cells(scenario), scenario.spin_hall_angle);
    spin_problem.magnetization.assign(cells(scenario), scenario.magnetization);
    spin_problem.reactions.assign(
        cells(scenario), spin::ReactionLengths{scenario.spin_flip,
                                                scenario.exchange,
                                                scenario.dephasing});
    spin_problem.active_cells.assign(cells(scenario), 1);
    spin_problem.region_ids = scenario.region_ids;
    if (spin_problem.region_ids.empty()) spin_problem.region_ids.assign(cells(scenario), 1);
    for (auto &bc : spin_problem.boundary.values) bc = spin::BoundaryCondition::insulating();
    if (scenario.left_spin_specified) {
        spin_problem.boundary[charge::Face::x_min] =
            spin::BoundaryCondition::specified_potential(scenario.left_spin_potential);
    }
    if (scenario.right_spin_sink) {
        spin_problem.boundary[charge::Face::x_max] = spin::BoundaryCondition::sink();
    }
    for (const auto &interface : scenario.interfaces) {
        if (interface.kind == FULLMAG_FDM_GPU_TRANSPORT_SPIN_INTERFACE_TRANSPARENT) {
            spin_problem.interfaces.push_back(spin::Interface::transparent(
                cpu_spin_face(interface), interface.from_cell, interface.to_cell));
        } else {
            spin_problem.interfaces.push_back(spin::Interface::mixing_conductance_v2(
                cpu_spin_face(interface), interface.from_cell, interface.to_cell,
                interface.g_up, interface.g_down, interface.g_r, interface.g_i,
                interface.magnetization));
        }
    }
    spin_problem.torque_targets.target_cells = scenario.torque_targets;
    if (spin_problem.torque_targets.target_cells.empty())
        spin_problem.torque_targets.target_cells.assign(cells(scenario), 1);
    spin_problem.torque_targets.saturation_magnetization_a_per_m.assign(cells(scenario), 8.0e5);
    spin_problem.torque_targets.gamma_e_rad_per_s_t = 1.76085963023e11;
    spin::SolverOptions options;
    options.relative_tolerance = 1.0e-10;
    options.absolute_tolerance_a = 1.0e-18;
    options.local_relative_tolerance = 1.0e-10;
    options.local_absolute_tolerance_a_per_m3 = 1.0e-5;
    options.max_iterations = 4000;
    options.gmres_restart = 40;
    const auto result = spin::solve(spin_problem, options);
    require(result.ok(), scenario.name + ": CPU spin solve failed: " + result.message);
    return {result, charge_interfaces};
}

uint64_t canonical_face_index(const Scenario &scenario, const InterfaceSpec &spec) {
    const uint64_t x = spec.positive_cell % scenario.nx;
    const uint64_t yz = spec.positive_cell / scenario.nx;
    const std::array<uint64_t, 3> positive_coordinates{x, yz % scenario.ny,
                                                       yz / scenario.ny};
    return face_index(scenario, spec.axis, positive_coordinates[spec.axis],
                      positive_coordinates[0], positive_coordinates[1],
                      positive_coordinates[2]);
}

fullmag_fdm_gpu_transport_spin_interface_v1 gpu_interface(
    const Scenario &scenario, const InterfaceSpec &spec) {
    fullmag_fdm_gpu_transport_spin_interface_v1 result{};
    init_record(result,
                spec.kind == FULLMAG_FDM_GPU_TRANSPORT_SPIN_INTERFACE_MIXING_CONDUCTANCE_V2
                    ? kCharge | FULLMAG_FDM_GPU_TRANSPORT_FEATURE_MIXING_V2
                    : kCharge);
    result.kind = spec.kind;
    result.axis = spec.axis;
    result.orientation = spec.from_cell == spec.negative_cell ? 1 : -1;
    result.negative_cell = spec.negative_cell;
    result.positive_cell = spec.positive_cell;
    result.from_cell = spec.from_cell;
    result.to_cell = spec.to_cell;
    result.canonical_face_index = canonical_face_index(scenario, spec);
    result.area = face_area(scenario, spec.axis);
    result.G_up = spec.g_up;
    result.G_down = spec.g_down;
    result.G_r = spec.g_r;
    result.G_i = spec.g_i;
    if (spec.kind ==
        FULLMAG_FDM_GPU_TRANSPORT_SPIN_INTERFACE_MIXING_CONDUCTANCE_V2) {
        // Deliberately disagree with m_stage: mixing must use the current
        // stage magnetization, never this frozen compatibility payload.
        result.magnetization_xyz[0] = 1.0;
        result.magnetization_xyz[1] = 0.0;
        result.magnetization_xyz[2] = 0.0;
    } else {
        std::copy(spec.magnetization.begin(), spec.magnetization.end(),
                  result.magnetization_xyz);
    }
    result.source_id = spec.source_id;
    result.topology_id = spec.topology_id;
    result.charge_edge_enabled =
        spec.kind == FULLMAG_FDM_GPU_TRANSPORT_SPIN_INTERFACE_TRANSPARENT ||
        spec.g_up + spec.g_down > 0.0;
    return result;
}

struct GpuResult {
    std::vector<double> mu;
    std::vector<double> q;
    std::vector<double> torque;
    std::vector<fullmag_fdm_gpu_transport_spin_observation_record_v1> observations;
    fullmag_fdm_gpu_steady_spin_solve_result_v1 diagnostics{};
};

struct SpinAudit {
    uint64_t hierarchy_builds = 0;
    uint64_t hierarchy_hits = 0;
    uint64_t amg_applies = 0;
    uint64_t host_fallbacks = 0;
    uint64_t fine_unknowns = 0;
    uint64_t coarse_unknowns = 0;
    uint32_t hierarchy_levels = 0;
    std::array<uint8_t, 32> hierarchy_digest{};
    uint64_t accepted_commits = 0;
    uint64_t failed_rollbacks = 0;
};

SpinAudit spin_audit(fullmag_fdm_gpu_transport_context_handle_v1 context) {
    SpinAudit audit{};
    require(fullmag_fdm_gpu_transport_test_spin_audit_v1(
                context, &audit.hierarchy_builds, &audit.hierarchy_hits,
                &audit.amg_applies, &audit.host_fallbacks,
                &audit.fine_unknowns, &audit.coarse_unknowns,
                &audit.hierarchy_levels, audit.hierarchy_digest.data(),
                &audit.accepted_commits, &audit.failed_rollbacks) ==
                FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK,
            "public spin audit failed");
    return audit;
}

uint64_t spin_workspace_bytes(fullmag_fdm_gpu_transport_context_handle_v1 context) {
    uint64_t bytes = 0;
    require(fullmag_fdm_gpu_transport_test_spin_workspace_bytes_v1(context, &bytes) ==
                FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK,
            "spin Krylov workspace audit failed");
    return bytes;
}

std::vector<double> read_llg_m(fullmag_fdm_backend *llg, uint64_t count) {
    std::vector<double> result(3 * count);
    require(fullmag_fdm_backend_copy_field_f64(
                llg, FULLMAG_FDM_OBSERVABLE_M, result.data(), result.size()) ==
                FULLMAG_FDM_OK,
            "public LLG magnetization readback failed");
    return result;
}

void require_vectors_identical(const std::string &label,
                               const std::vector<double> &left,
                               const std::vector<double> &right) {
    require(left.size() == right.size(), label + ": vector length differs");
    double max_difference = 0.0;
    double max_scale = 0.0;
    uint64_t max_index = 0;
    for (uint64_t index = 0; index < left.size(); ++index) {
        const double difference = std::abs(left[index] - right[index]);
        if (difference > max_difference) {
            max_difference = difference;
            max_index = index;
        }
        max_scale = std::max(max_scale,
                             std::max(std::abs(left[index]), std::abs(right[index])));
    }
    char difference_text[64]{};
    char scale_text[64]{};
    std::snprintf(difference_text, sizeof(difference_text), "%.17e", max_difference);
    std::snprintf(scale_text, sizeof(scale_text), "%.17e", max_scale);
    require(max_difference == 0.0,
            label + ": vectors differ at index " + std::to_string(max_index) +
                ", max_abs=" + difference_text + ", scale=" + scale_text);
}

void require_retry_matches_fresh(
    const std::string &label,
    const SpinAudit &before_fresh,
    const SpinAudit &after_fresh,
    const SpinAudit &before_retry,
    const SpinAudit &after_retry)
{
    const auto delta = [](uint64_t after, uint64_t before) {
        return after - before;
    };
    const std::string fresh_counters =
        "builds=" + std::to_string(delta(after_fresh.hierarchy_builds,
                                           before_fresh.hierarchy_builds)) +
        ",hits=" + std::to_string(delta(after_fresh.hierarchy_hits,
                                         before_fresh.hierarchy_hits)) +
        ",amg=" + std::to_string(delta(after_fresh.amg_applies,
                                        before_fresh.amg_applies)) +
        ",fallbacks=" + std::to_string(delta(after_fresh.host_fallbacks,
                                              before_fresh.host_fallbacks));
    const std::string retry_counters =
        "builds=" + std::to_string(delta(after_retry.hierarchy_builds,
                                           before_retry.hierarchy_builds)) +
        ",hits=" + std::to_string(delta(after_retry.hierarchy_hits,
                                         before_retry.hierarchy_hits)) +
        ",amg=" + std::to_string(delta(after_retry.amg_applies,
                                        before_retry.amg_applies)) +
        ",fallbacks=" + std::to_string(delta(after_retry.host_fallbacks,
                                              before_retry.host_fallbacks));
    require(after_fresh.accepted_commits - before_fresh.accepted_commits == 1 &&
                after_retry.accepted_commits - before_retry.accepted_commits == 1,
            label + ": accepted commit delta differs from fresh baseline");
    require(after_fresh.hierarchy_builds - before_fresh.hierarchy_builds ==
                after_retry.hierarchy_builds - before_retry.hierarchy_builds &&
                after_fresh.hierarchy_hits - before_fresh.hierarchy_hits ==
                after_retry.hierarchy_hits - before_retry.hierarchy_hits &&
                after_fresh.amg_applies - before_fresh.amg_applies ==
                after_retry.amg_applies - before_retry.amg_applies &&
                after_fresh.host_fallbacks - before_fresh.host_fallbacks ==
                after_retry.host_fallbacks - before_retry.host_fallbacks,
            label + ": sparse hierarchy counter deltas differ: fresh(" +
                fresh_counters + ") retry(" + retry_counters + ")");
    require(after_fresh.fine_unknowns == after_retry.fine_unknowns &&
                after_fresh.coarse_unknowns == after_retry.coarse_unknowns &&
                after_fresh.hierarchy_levels == after_retry.hierarchy_levels &&
                after_fresh.hierarchy_digest == after_retry.hierarchy_digest,
            label + ": accepted sparse hierarchy provenance differs: fresh(fine=" +
                std::to_string(after_fresh.fine_unknowns) + ",coarse=" +
                std::to_string(after_fresh.coarse_unknowns) + ",levels=" +
                std::to_string(after_fresh.hierarchy_levels) + ") retry(fine=" +
                std::to_string(after_retry.fine_unknowns) + ",coarse=" +
                std::to_string(after_retry.coarse_unknowns) + ",levels=" +
                std::to_string(after_retry.hierarchy_levels) + ")");
}

void require_observations_equal(
    const std::string &label,
    const std::vector<fullmag_fdm_gpu_transport_spin_observation_record_v1> &left,
    const std::vector<fullmag_fdm_gpu_transport_spin_observation_record_v1> &right)
{
    require(left.size() == right.size(),
            label + ": accepted observation count differs from fresh baseline");
    constexpr size_t numeric_offset = offsetof(
        fullmag_fdm_gpu_transport_spin_observation_record_v1,
        charge_from_trace_v);
    constexpr size_t numeric_count =
        (sizeof(fullmag_fdm_gpu_transport_spin_observation_record_v1) -
         numeric_offset) / sizeof(double);
    for (uint64_t index = 0; index < left.size(); ++index) {
        require(std::memcmp(&left[index], &right[index], numeric_offset) == 0,
                label + ": accepted observation metadata differs at record " +
                    std::to_string(index));
        const auto *left_values = reinterpret_cast<const double *>(
            reinterpret_cast<const uint8_t *>(&left[index]) + numeric_offset);
        const auto *right_values = reinterpret_cast<const double *>(
            reinterpret_cast<const uint8_t *>(&right[index]) + numeric_offset);
        require_vectors_identical(
            label + ": accepted observation values at record " +
                std::to_string(index),
            std::vector<double>(left_values, left_values + numeric_count),
            std::vector<double>(right_values, right_values + numeric_count));
    }
}

struct BoundSpinCheckpoint {
    std::vector<uint8_t> payload;
    fullmag_fdm_gpu_transport_checkpoint_export_result_v1 metadata;
};

BoundSpinCheckpoint require_bound_spin_checkpoint(
    fullmag_fdm_gpu_transport_context_handle_v1 context,
    const fullmag_fdm_gpu_charge_snapshot_info_v1 &snapshot,
    const uint8_t *static_digest)
{
    constexpr uint32_t include_charge_and_spin = UINT32_C(0x3f);
    fullmag_fdm_gpu_transport_checkpoint_size_request_v1 size_request{};
    fullmag_fdm_gpu_transport_checkpoint_size_result_v1 size_result{};
    init_record(size_request, kChargeSpin | kCheckpoint);
    init_record(size_result, kChargeSpin | kCheckpoint);
    size_request.context_handle = context;
    size_request.snapshot_handle = snapshot.snapshot_handle;
    size_request.accepted_sequence = snapshot.accepted_sequence;
    size_request.schema_version = FULLMAG_FDM_GPU_TRANSPORT_CHECKPOINT_SCHEMA_V1;
    size_request.inclusion_mask = include_charge_and_spin;
    std::memcpy(size_request.static_descriptor_digest, static_digest, 32);
    const uint64_t before_size = latest_telemetry_cursor(context);
    fullmag_fdm_gpu_transport_telemetry_v1 accepted_stage{};
    uint64_t accepted_stage_count = 0;
    require(before_size != 0 &&
                fullmag_fdm_gpu_transport_query_telemetry_v1(
                    context, before_size - 1, &accepted_stage, 1, &accepted_stage_count) ==
                    FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK &&
                accepted_stage_count == 1 &&
                accepted_stage.reason == FULLMAG_FDM_GPU_TRANSPORT_TELEMETRY_REASON_SOLVED_TRANSPORT_RHS,
            "accepted endpoint solve provenance is missing");
    require(fullmag_fdm_gpu_transport_checkpoint_query_size_v1(&size_request, &size_result) ==
                FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK &&
                size_result.required_bytes != 0 && size_result.section_count == 20,
            "bound spin checkpoint size query failed");
    require(latest_telemetry_cursor(context) == before_size,
            "checkpoint size query observed fields or changed the transfer audit");

    std::vector<uint8_t> payload(size_result.required_bytes);
    fullmag_fdm_gpu_transport_buffer_view_v1 view{};
    init_record(view);
    view.address = reinterpret_cast<uint64_t>(payload.data());
    view.element_count = payload.size();
    view.byte_stride = 1;
    view.byte_length = payload.size();
    view.element_type = FULLMAG_FDM_GPU_TRANSPORT_ELEMENT_TYPE_RAW_BYTES;
    view.pointer_space = FULLMAG_FDM_GPU_TRANSPORT_POINTER_SPACE_HOST_WRITE_ONLY;
    view.component_order = FULLMAG_FDM_GPU_TRANSPORT_COMPONENT_ORDER_SCALAR;
    fullmag_fdm_gpu_transport_checkpoint_export_request_v1 export_request{};
    init_record(export_request, kChargeSpin | kCheckpoint);
    export_request.context_handle = context;
    export_request.snapshot_handle = snapshot.snapshot_handle;
    export_request.accepted_sequence = snapshot.accepted_sequence;
    export_request.cadence_id = 1;
    export_request.destination_view_ptr = reinterpret_cast<uint64_t>(&view);
    export_request.exact_capacity = payload.size();
    export_request.expected_size = payload.size();
    export_request.inclusion_mask = include_charge_and_spin;
    auto export_once = [&]() {
        fullmag_fdm_gpu_transport_checkpoint_export_result_v1 result{};
        init_record(result, kChargeSpin | kCheckpoint);
        require(fullmag_fdm_gpu_transport_checkpoint_export_v1(&export_request, &result) ==
                    FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK &&
                    result.committed_bytes == payload.size(),
                "bound spin checkpoint export failed");
        return result;
    };

    const auto first = export_once();
    const auto &digest = accepted_stage.scientific_continuation_digest;
    require(std::search(payload.begin(), payload.end(), digest, digest + sizeof(digest)) !=
                payload.end(),
            "field reconstruction changed the accepted endpoint compute digest");
    const uint64_t first_cursor = latest_telemetry_cursor(context);
    const auto second = export_once();
    const uint64_t second_cursor = latest_telemetry_cursor(context);
    require(first_cursor - before_size == second_cursor - first_cursor + 2,
            "the accepted spin observations must be reconstructed on the first export only");
    require(std::memcmp(first.spin_digest, second.spin_digest, 32) == 0 &&
                std::memcmp(first.warm_start_digest, second.warm_start_digest, 32) == 0,
            "repeat checkpoint export changed the accepted scientific state");
    return {std::move(payload), second};
}

std::vector<double> readback(
    fullmag_fdm_gpu_transport_context_handle_v1 context,
    const fullmag_fdm_gpu_charge_snapshot_info_v1 &snapshot,
    uint32_t field_id, uint64_t count) {
    std::vector<double> values(count);
    auto destination = host_write_view(values);
    if (field_id == FULLMAG_FDM_GPU_TRANSPORT_ARTIFACT_FIELD_Q_IA)
        destination.component_order =
            FULLMAG_FDM_GPU_TRANSPORT_COMPONENT_ORDER_ORIENTED_FACE_XYZ;
    fullmag_fdm_gpu_transport_artifact_request_v1 request{};
    init_record(request, kCharge | kReadback);
    request.context_handle = context;
    request.snapshot_handle = snapshot.snapshot_handle;
    request.field_id = field_id;
    request.cadence = FULLMAG_FDM_GPU_TRANSPORT_ARTIFACT_CADENCE_EXPLICIT_REQUEST;
    request.range_count = count;
    request.destination_view_ptr = reinterpret_cast<uint64_t>(&destination);
    request.expected_bytes = count * sizeof(double);
    request.accepted_sequence = snapshot.accepted_sequence;
    const uint32_t status = fullmag_fdm_gpu_transport_readback_artifact_v1(&request);
    if (status != FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK)
        std::fprintf(stderr, "artifact readback field=%u count=%llu status=%u\n",
                     field_id, static_cast<unsigned long long>(count), status);
    require(status == FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK,
            "public GPU artifact readback failed");
    return values;
}

void set_checkpoint_identity(
    fullmag_fdm_backend *backend,
    fullmag_fdm_integrator integrator)
{
    fullmag_fdm_execution_receipt_v2 receipt{};
    receipt.abi_version = FULLMAG_FDM_EXECUTION_RECEIPT_ABI_V2;
    receipt.struct_size = sizeof(receipt);
    require(fullmag_fdm_backend_execution_receipt_v2(backend, &receipt) ==
              FULLMAG_FDM_OK,
          "checkpoint device receipt query failed");
    require(receipt.device_ordinal >= 0,
          "checkpoint device receipt has no CUDA ordinal");
    fullmag_fdm_checkpoint_execution_identity_v3 identity{};
    identity.abi_version = FULLMAG_FDM_CHECKPOINT_EXECUTION_IDENTITY_ABI_V3;
    identity.struct_size = sizeof(identity);
    identity.requested_backend = FULLMAG_FDM_CHECKPOINT_BACKEND_FDM;
    identity.resolved_backend = FULLMAG_FDM_CHECKPOINT_BACKEND_FDM;
    identity.executed_backend = FULLMAG_FDM_CHECKPOINT_BACKEND_FDM;
    identity.requested_policy = FULLMAG_FDM_CHECKPOINT_POLICY_STRICT;
    identity.resolved_policy = FULLMAG_FDM_CHECKPOINT_POLICY_STRICT;
    identity.executed_policy = FULLMAG_FDM_CHECKPOINT_POLICY_STRICT;
    identity.requested_realization = FULLMAG_FDM_CHECKPOINT_REALIZATION_CUDA_FDM;
    identity.resolved_realization = FULLMAG_FDM_CHECKPOINT_REALIZATION_CUDA_FDM;
    identity.executed_realization = FULLMAG_FDM_CHECKPOINT_REALIZATION_CUDA_FDM;
    identity.requested_device = FULLMAG_FDM_CHECKPOINT_DEVICE_GPU;
    identity.resolved_device = FULLMAG_FDM_CHECKPOINT_DEVICE_GPU;
    identity.executed_device = FULLMAG_FDM_CHECKPOINT_DEVICE_GPU;
    identity.requested_precision = FULLMAG_FDM_PRECISION_DOUBLE;
    identity.resolved_precision = FULLMAG_FDM_PRECISION_DOUBLE;
    identity.executed_precision = FULLMAG_FDM_PRECISION_DOUBLE;
    identity.requested_integrator = integrator;
    identity.resolved_integrator = integrator;
    identity.executed_integrator = integrator;
    identity.device_ordinal = receipt.device_ordinal;
    require(fullmag_fdm_backend_set_checkpoint_execution_identity_v3(
              backend, &identity) == FULLMAG_FDM_OK,
          "checkpoint execution identity setup failed");
}

uint64_t query_torque_fsal_hits(
    fullmag_fdm_gpu_transport_context_handle_v1 context)
{
    uint64_t hits = 0;
    require(fullmag_fdm_gpu_transport_test_torque_fsal_hits_v1(context, &hits) ==
                FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK,
            "torque FSAL hit count query failed");
    return hits;
}

uint64_t advance_telemetry_cursor(
    fullmag_fdm_gpu_transport_context_handle_v1 context,
    uint64_t cursor)
{
    std::array<fullmag_fdm_gpu_transport_telemetry_v1, 128> records{};
    while (true) {
        uint64_t count = 0;
        require(fullmag_fdm_gpu_transport_query_telemetry_v1(
                    context, cursor, records.data(), records.size(), &count) ==
                    FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK,
                "incremental transport telemetry cursor query failed");
        if (count == 0) return cursor;
        cursor = records[count - 1].audit_sequence;
        if (count < records.size()) return cursor;
    }
}

void require_warm_first_rk_stage(
    fullmag_fdm_gpu_transport_context_handle_v1 context, uint64_t cursor,
    uint64_t cell_count, bool expect_fsal_hit)
{
    std::array<fullmag_fdm_gpu_transport_telemetry_v1, 32> records{};
    uint64_t count = 0;
    require(fullmag_fdm_gpu_transport_query_telemetry_v1(
                context, cursor, records.data(), records.size(), &count) ==
                FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK,
            "warm RK4 stage telemetry query failed");
    bool copied_seed = false;
    bool had_stage1_d2d = false;
    bool had_stage1_scalar_d2h = false;
    bool had_stage1_sync = false;
    bool converged_from_seed = false;
    for (uint64_t i = 0; i < count; ++i) {
        const auto &record = records[i];
        if (record.stage_id != 1) continue;
        if (record.reason == FULLMAG_FDM_GPU_TRANSPORT_TELEMETRY_REASON_SOLVE_STATE_D2D) {
            had_stage1_d2d = true;
            copied_seed = record.count == 6 && record.bytes == 6 * cell_count * sizeof(double);
        }
        if (record.reason == FULLMAG_FDM_GPU_TRANSPORT_TELEMETRY_REASON_SCALAR_REDUCTION_D2H)
            had_stage1_scalar_d2h = true;
        if (record.reason == FULLMAG_FDM_GPU_TRANSPORT_TELEMETRY_REASON_STREAM_SYNCHRONIZE)
            had_stage1_sync = true;
        if (record.reason == FULLMAG_FDM_GPU_TRANSPORT_TELEMETRY_REASON_SOLVED_TRANSPORT_RHS)
            converged_from_seed = record.iteration == 0 && record.count == 1 && record.bytes == 0;
    }
    if (expect_fsal_hit) {
        require(converged_from_seed && !had_stage1_d2d && !had_stage1_scalar_d2h && !had_stage1_sync,
                "RK4 stage 1 did not reuse the committed FSAL torque without a spin solve");
    } else {
        require(copied_seed && converged_from_seed,
                "RK4 did not reuse the accepted spin solution");
    }
}

void require_cold_first_rk_stage(
    fullmag_fdm_gpu_transport_context_handle_v1 context, uint64_t cursor,
    uint64_t cell_count)
{
    std::array<fullmag_fdm_gpu_transport_telemetry_v1, 32> records{};
    uint64_t count = 0;
    require(fullmag_fdm_gpu_transport_query_telemetry_v1(
                context, cursor, records.data(), records.size(), &count) ==
                FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK,
            "cold RK4 stage telemetry query failed");
    bool staged_without_seed = false;
    bool solved_stage1 = false;
    for (uint64_t i = 0; i < count; ++i) {
        const auto &record = records[i];
        if (record.stage_id != 1) continue;
        if (record.reason == FULLMAG_FDM_GPU_TRANSPORT_TELEMETRY_REASON_SOLVE_STATE_D2D)
            staged_without_seed = record.count == 3 && record.bytes == 3 * cell_count * sizeof(double);
        if (record.reason == FULLMAG_FDM_GPU_TRANSPORT_TELEMETRY_REASON_SOLVED_TRANSPORT_RHS)
            solved_stage1 = record.count == 1 && record.bytes == 0;
    }
    require(staged_without_seed && solved_stage1,
            "RK4 stage 1 reused a stale accepted spin seed after state upload");
}

void verify_bound_rk4_checkpoint_continuation(
    fullmag_fdm_backend *continuous, const fullmag_fdm_plan_desc &plan,
    const fullmag_fdm_gpu_transport_context_create_request_v1 &create,
    const fullmag_fdm_gpu_transport_static_descriptor_v1 &descriptor,
    const fullmag_fdm_gpu_transport_llg_binding_v1 &binding,
    const fullmag_fdm_gpu_charge_snapshot_info_v1 &snapshot, uint64_t cell_count,
    bool nonzero_seed)
{
    constexpr double dt = 1.0e-18;
    set_checkpoint_identity(continuous, plan.integrator);
    uint64_t size = 0;
    require(fullmag_fdm_backend_llg_checkpoint_query_size_v4(continuous, &size) ==
                FULLMAG_FDM_OK && size > 0, "bound LLG checkpoint size failed");
    std::vector<uint8_t> llg_checkpoint(size);
    fullmag_fdm_llg_checkpoint_info_v4 llg_metadata{};
    require(fullmag_fdm_backend_llg_checkpoint_export_v4(
                continuous, llg_checkpoint.data(), size, &llg_metadata) ==
                FULLMAG_FDM_OK, "bound LLG checkpoint export failed");
    if (nonzero_seed) {
        require(spin_workspace_bytes(binding.transport_context) > 0,
                "accepted RK4 step discarded its Krylov workspace");
    }
    const auto spin_checkpoint = require_bound_spin_checkpoint(
        binding.transport_context, snapshot, descriptor.descriptor_digest);
    require(spin_workspace_bytes(binding.transport_context) == 0,
            "full spin observation retained the Krylov workspace");
    const auto source = host_view(spin_checkpoint.payload.data(),
                                  spin_checkpoint.payload.size(), 1);

    fullmag_fdm_gpu_transport_context_create_result_v1 restored_context{};
    init_record(restored_context, create.required_features);
    require(fullmag_fdm_gpu_transport_context_create_v1(&create, &restored_context) ==
                FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK &&
            fullmag_fdm_gpu_transport_static_descriptor_upload_v1(
                restored_context.context_handle, &descriptor) ==
                FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK,
            "bound spin restore context setup failed");
    fullmag_fdm_gpu_transport_checkpoint_import_request_v1 import_request{};
    init_record(import_request, kChargeSpin | kCheckpoint);
    import_request.context_handle = restored_context.context_handle;
    import_request.source_view_ptr = reinterpret_cast<uint64_t>(&source);
    std::memcpy(import_request.expected_payload_sha256,
                spin_checkpoint.metadata.payload_sha256, 32);
    std::memcpy(import_request.device_uuid, restored_context.device_uuid, 16);
    std::memcpy(import_request.build_digest, restored_context.build_digest, 32);
    std::memcpy(import_request.static_descriptor_digest, descriptor.descriptor_digest, 32);
    std::memcpy(import_request.audit_parent_digest,
                spin_checkpoint.metadata.operation_audit_digest, 32);
    import_request.restore_policy =
        FULLMAG_FDM_GPU_TRANSPORT_CHECKPOINT_RESTORE_POLICY_EXACT_SAME_DEVICE_BUILD;
    import_request.expected_bytes = spin_checkpoint.payload.size();
    fullmag_fdm_gpu_transport_checkpoint_restore_result_v1 imported{};
    init_record(imported, kChargeSpin | kCheckpoint);
    require(fullmag_fdm_gpu_transport_checkpoint_import_v1(&import_request, &imported) ==
                FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK,
            "bound spin restore failed");

    auto restored_binding = binding;
    restored_binding.transport_context = restored_context.context_handle;
    restored_binding.charge_snapshot = imported.snapshot_handle;
    restored_binding.accepted_sequence = imported.accepted_sequence;
    fullmag_fdm_backend *restored = fullmag_fdm_backend_create(&plan);
    require(restored != nullptr, "bound LLG restore context creation failed");
    set_checkpoint_identity(restored, plan.integrator);
    const auto require_restore_ok = [&](int status, const std::string &operation) {
        if (status == FULLMAG_FDM_OK) return;
        const char *diagnostic = fullmag_fdm_backend_last_error(restored);
        fail(operation + ": " + (diagnostic == nullptr ? "no diagnostic" : diagnostic));
    };
    require_restore_ok(fullmag_fdm_backend_llg_checkpoint_import_v4(
                           restored, llg_checkpoint.data(), size, &llg_metadata),
                       "bound LLG checkpoint import failed");
    require_restore_ok(fullmag_fdm_context_bind_gpu_transport_v1(restored, &restored_binding),
                       "restored transport binding failed");

    auto restored_snapshot = snapshot;
    restored_snapshot.snapshot_handle = imported.snapshot_handle;
    restored_snapshot.accepted_sequence = imported.accepted_sequence;
    uint64_t continuous_cursor = latest_telemetry_cursor(binding.transport_context);
    uint64_t restored_cursor = latest_telemetry_cursor(restored_binding.transport_context);
    for (int step = 0; step < 2; ++step) {
        continuous_cursor = advance_telemetry_cursor(binding.transport_context, continuous_cursor);
        restored_cursor = advance_telemetry_cursor(restored_binding.transport_context, restored_cursor);
        const uint64_t continuous_hits_before = query_torque_fsal_hits(binding.transport_context);
        const uint64_t restored_hits_before = query_torque_fsal_hits(restored_binding.transport_context);
        const SpinAudit before_step = spin_audit(binding.transport_context);
        fullmag_fdm_step_stats expected{}, actual{};
        require(fullmag_fdm_backend_step(continuous, dt, &expected) == FULLMAG_FDM_OK &&
                fullmag_fdm_backend_step(restored, dt, &actual) == FULLMAG_FDM_OK &&
                expected.time_seconds == actual.time_seconds && expected.step == actual.step,
                "restored bound RK4 step failed");
        const uint64_t continuous_hits_after = query_torque_fsal_hits(binding.transport_context);
        const uint64_t restored_hits_after = query_torque_fsal_hits(restored_binding.transport_context);
        require(continuous_hits_after == continuous_hits_before + 1,
                "continuous bound RK4 step did not record an FSAL torque hit");
        require(restored_hits_after == restored_hits_before + (step == 0 ? 0 : 1),
                "restored bound RK4 step had unexpected FSAL torque hit behavior");
        require_warm_first_rk_stage(binding.transport_context, continuous_cursor, cell_count, true);
        require_warm_first_rk_stage(restored_binding.transport_context, restored_cursor, cell_count, step > 0);
        if (nonzero_seed) {
            // The unchanged accepted endpoint already meets the tolerance at k1.
            const SpinAudit after_step = spin_audit(binding.transport_context);
            const uint64_t preparations =
                (after_step.hierarchy_builds - before_step.hierarchy_builds) +
                (after_step.hierarchy_hits - before_step.hierarchy_hits);
            require(preparations < 5, "converged RK4 seed prepared AMG");
        }
        const auto left = read_llg_m(continuous, cell_count);
        const auto right = read_llg_m(restored, cell_count);
        require(left.size() == right.size() &&
                std::memcmp(left.data(), right.data(), left.size() * sizeof(double)) == 0,
                "bound RK4 restart changed magnetization bits");
    }
    const auto left = require_bound_spin_checkpoint(
        binding.transport_context, snapshot, descriptor.descriptor_digest);
    const auto right = require_bound_spin_checkpoint(
        restored_binding.transport_context, restored_snapshot, descriptor.descriptor_digest);
    require(std::memcmp(left.metadata.spin_digest, right.metadata.spin_digest, 32) == 0 &&
            std::memcmp(left.metadata.warm_start_digest,
                        right.metadata.warm_start_digest, 32) == 0,
            "bound RK4 restart changed the committed spin state");
    fullmag_fdm_backend_destroy(restored);
    require(fullmag_fdm_gpu_charge_snapshot_destroy_v1(imported.snapshot_handle) ==
                FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK &&
            fullmag_fdm_gpu_transport_context_destroy_v1(restored_context.context_handle) ==
                FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK, "bound spin restore cleanup failed");
}

std::vector<fullmag_fdm_gpu_transport_spin_observation_record_v1>
readback_observations(
    fullmag_fdm_gpu_transport_context_handle_v1 context,
    const fullmag_fdm_gpu_charge_snapshot_info_v1 &snapshot, uint64_t count) {
    std::vector<fullmag_fdm_gpu_transport_spin_observation_record_v1> values(count);
    auto destination = observation_write_view(values);
    fullmag_fdm_gpu_transport_artifact_request_v1 request{};
    init_record(request, kCharge | kReadback);
    request.context_handle = context;
    request.snapshot_handle = snapshot.snapshot_handle;
    request.field_id = FULLMAG_FDM_GPU_TRANSPORT_ARTIFACT_FIELD_TRANSPORT_OBSERVATIONS;
    request.cadence = FULLMAG_FDM_GPU_TRANSPORT_ARTIFACT_CADENCE_EXPLICIT_REQUEST;
    request.range_count = count;
    request.destination_view_ptr = reinterpret_cast<uint64_t>(&destination);
    request.expected_bytes = count * sizeof(values[0]);
    request.accepted_sequence = snapshot.accepted_sequence;
    require(fullmag_fdm_gpu_transport_readback_artifact_v1(&request) ==
                FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK,
            "public typed GPU observation readback failed");
    return values;
}

GpuResult solve_gpu(const Scenario &scenario) {
    int device = -1;
    require(cudaGetDevice(&device) == cudaSuccess,
            "an actual CUDA device is required; SKIP is forbidden");
    fullmag_fdm_gpu_transport_context_create_request_v1 create{};
    const bool has_mixing = std::any_of(
        scenario.interfaces.begin(), scenario.interfaces.end(),
        [](const InterfaceSpec &interface) {
            return interface.kind ==
                   FULLMAG_FDM_GPU_TRANSPORT_SPIN_INTERFACE_MIXING_CONDUCTANCE_V2;
        });
    const uint64_t create_features = kChargeSpin | kReadback | kCheckpoint |
        (has_mixing ? FULLMAG_FDM_GPU_TRANSPORT_FEATURE_MIXING_V2 : 0);
    init_record(create, create_features);
    create.device_ordinal = device;
    create.precision = FULLMAG_FDM_GPU_TRANSPORT_PRECISION_DOUBLE;
    create.strict_residency = FULLMAG_FDM_GPU_TRANSPORT_BOOL_TRUE;
    create.deterministic = FULLMAG_FDM_GPU_TRANSPORT_BOOL_TRUE;
    create.stream_policy = FULLMAG_FDM_GPU_TRANSPORT_STREAM_POLICY_CONTEXT_OWNED_SINGLE_STREAM;
    create.allocator_limit = 128ULL * 1024ULL * 1024ULL;
    create.workspace_limit = 128ULL * 1024ULL * 1024ULL;
    create.requested_device_features = create_features;
    fullmag_fdm_gpu_transport_context_create_result_v1 created{};
    init_record(created, create_features);
    require(fullmag_fdm_gpu_transport_context_create_v1(&create, &created) ==
                FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK,
            scenario.name + ": GPU context create failed");

    std::vector<fullmag_fdm_gpu_transport_spin_cell_v1> cell_records(cells(scenario));
    for (uint64_t cell = 0; cell < cells(scenario); ++cell) {
        auto &record = cell_records[cell];
        init_record(record, kCharge);
        record.active = record.conductor = record.spin_active = 1;
        record.torque_target = scenario.torque_targets.empty()
            ? 1 : scenario.torque_targets[cell];
        record.material_index = 7;
        record.region_id = scenario.region_ids.empty() ? 1 : scenario.region_ids[cell];
        record.saturation_magnetization = 8.0e5;
    }
    fullmag_fdm_gpu_transport_spin_material_v1 material{};
    init_record(material, kCharge);
    material.material_index = 7;
    material.conductivity = scenario.conductivity;
    material.material_revision = 17;
    material.spin_conductivity = scenario.spin_conductivity;
    material.polarization = scenario.polarization;
    material.spin_hall_angle = scenario.spin_hall_angle;
    material.spin_flip_length = scenario.spin_flip;
    material.exchange_length = scenario.exchange;
    material.dephasing_length = scenario.dephasing;
    material.spin_revision = 19;
    std::vector<fullmag_fdm_gpu_transport_spin_interface_v1> interfaces;
    interfaces.reserve(scenario.interfaces.size());
    for (const auto &spec : scenario.interfaces) interfaces.push_back(gpu_interface(scenario, spec));
    std::vector<fullmag_fdm_gpu_transport_charge_face_v1> charge_faces;
    std::vector<fullmag_fdm_gpu_transport_spin_boundary_face_v1> spin_faces;
    append_external_faces(scenario, charge_faces, spin_faces);
    // Exercise lookup against caller order that differs from the device order,
    // including cases with specified spin potentials and sink boundaries.
    std::reverse(spin_faces.begin(), spin_faces.end());
    fullmag_fdm_gpu_transport_formula_ids_v1 formula{};
    init_record(formula, kCharge);
    formula.formula_id = FULLMAG_FDM_GPU_TRANSPORT_CHARGE_FORMULA_OHMIC_FV_V1;
    formula.operator_id = FULLMAG_FDM_GPU_TRANSPORT_CHARGE_OPERATOR_CONSERVATIVE_FV_V1;
    formula.engine_id = FULLMAG_FDM_GPU_TRANSPORT_CHARGE_ENGINE_CG_DEVICE_AMG_V1;
    formula.residual_id = FULLMAG_FDM_GPU_TRANSPORT_CHARGE_RESIDUAL_FIXED_TREE_FP64_V1;
    formula.operator_revision = 23;
    formula.spin_formula_id = FULLMAG_FDM_GPU_TRANSPORT_SPIN_FORMULA_ONE_WAY_FULLMAG_V1;
    formula.spin_operator_id = FULLMAG_FDM_GPU_TRANSPORT_SPIN_OPERATOR_FV_UPWIND_V1;
    formula.electric_reconstruction_id =
        FULLMAG_FDM_GPU_TRANSPORT_ELECTRIC_RECONSTRUCTION_EXACT_FACE_CURRENT_V1;
    formula.interface_formula_id =
        FULLMAG_FDM_GPU_TRANSPORT_INTERFACE_FORMULA_MAGNETOELECTRONIC_FULLMAG_V2;
    formula.torque_operator_id =
        FULLMAG_FDM_GPU_TRANSPORT_TORQUE_OPERATOR_CELL_SURFACE_BALANCE_V1;
    formula.spin_engine_id = FULLMAG_FDM_GPU_TRANSPORT_SPIN_ENGINE_BLOCK_GMRES_CUDA_V1;
    formula.preconditioner_id =
        FULLMAG_FDM_GPU_TRANSPORT_SPIN_PRECONDITIONER_COMPONENT_AMG_BLOCK_JACOBI_V1;
    formula.spin_residual_id = FULLMAG_FDM_GPU_TRANSPORT_SPIN_RESIDUAL_INTEGRATED_L2_V1;
    formula.local_residual_id = FULLMAG_FDM_GPU_TRANSPORT_SPIN_LOCAL_RESIDUAL_FV_V1;
    formula.spin_operator_revision = 29;
    formula.preconditioner_revision = 31;
    formula.gamma_e = 1.76085963023e11;
    formula.gmres_restart = 50;
    std::array<fullmag_fdm_gpu_transport_buffer_view_v1, 6> views{{
        host_view(cell_records.data(), cell_records.size(), sizeof(cell_records[0])),
        host_view(&material, 1, sizeof(material)),
        host_view(interfaces.data(), interfaces.size(), sizeof(fullmag_fdm_gpu_transport_spin_interface_v1)),
        host_view(charge_faces.data(), charge_faces.size(), sizeof(charge_faces[0])),
        host_view(spin_faces.data(), spin_faces.size(), sizeof(spin_faces[0])),
        host_view(&formula, 1, sizeof(formula)),
    }};
    fullmag_fdm_gpu_transport_static_descriptor_v1 descriptor{};
    init_record(descriptor,
                kChargeSpin |
                    (has_mixing ? FULLMAG_FDM_GPU_TRANSPORT_FEATURE_MIXING_V2 : 0));
    descriptor.grid[0] = scenario.nx;
    descriptor.grid[1] = scenario.ny;
    descriptor.grid[2] = scenario.nz;
    descriptor.cell_size[0] = scenario.dx;
    descriptor.cell_size[1] = scenario.dy;
    descriptor.cell_size[2] = scenario.dz;
    descriptor.descriptor_revision = 37;
    descriptor.source_revision = 41;
    std::fill(std::begin(descriptor.descriptor_digest),
              std::end(descriptor.descriptor_digest), 0x91);
    descriptor.masks_view_ptr = reinterpret_cast<uint64_t>(&views[0]);
    descriptor.materials_view_ptr = reinterpret_cast<uint64_t>(&views[1]);
    descriptor.interfaces_view_ptr = reinterpret_cast<uint64_t>(&views[2]);
    descriptor.charge_faces_view_ptr = reinterpret_cast<uint64_t>(&views[3]);
    descriptor.spin_faces_view_ptr = reinterpret_cast<uint64_t>(&views[4]);
    descriptor.formula_ids_view_ptr = reinterpret_cast<uint64_t>(&views[5]);
    const auto prepare_charge_snapshot = [&](fullmag_fdm_gpu_transport_context_handle_v1 context) {
        require(fullmag_fdm_gpu_transport_static_descriptor_upload_v1(
                    context, &descriptor) == FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK,
                scenario.name + ": GPU descriptor upload failed");
        fullmag_fdm_gpu_charge_solve_request_v1 charge_request{};
        init_record(charge_request, kCharge);
        charge_request.context_handle = context;
        charge_request.solver_policy = FULLMAG_FDM_GPU_TRANSPORT_CHARGE_SOLVER_POLICY_CG_DEVICE_AMG_V1;
        charge_request.gauge_policy =
            FULLMAG_FDM_GPU_TRANSPORT_GAUGE_POLICY_BOUNDARY_REFERENCE_PER_COMPONENT;
        charge_request.attempt_id = 43;
        charge_request.stage_id = 47;
        charge_request.source_revision = descriptor.source_revision;
        charge_request.static_revision = descriptor.descriptor_revision;
        charge_request.relative_tolerance = 1.0e-12;
        charge_request.max_iterations = 1000;
        fullmag_fdm_gpu_charge_solve_result_v1 charge_result{};
        init_record(charge_result, kCharge);
        require(fullmag_fdm_gpu_transport_solve_charge_v1(&charge_request, &charge_result) ==
                    FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK,
                scenario.name + ": GPU charge solve failed");
        fullmag_fdm_gpu_charge_snapshot_info_v1 snapshot{};
        init_record(snapshot, kCharge);
        require(fullmag_fdm_gpu_transport_accept_charge_snapshot_v1(
                    context, charge_result.provisional_generation, &snapshot) ==
                    FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK,
                scenario.name + ": GPU charge snapshot accept failed");
        return snapshot;
    };
    auto snapshot = prepare_charge_snapshot(created.context_handle);

    std::vector<double> magnetization(3 * cells(scenario));
    for (uint64_t cell = 0; cell < cells(scenario); ++cell)
        for (uint32_t component = 0; component < 3; ++component)
            magnetization[component * cells(scenario) + cell] = scenario.magnetization[component];
    double *m_device = nullptr;
    double *torque_device = nullptr;
    require(cudaMalloc(reinterpret_cast<void **>(&m_device), magnetization.size() * sizeof(double)) == cudaSuccess &&
                cudaMalloc(reinterpret_cast<void **>(&torque_device), magnetization.size() * sizeof(double)) == cudaSuccess,
            scenario.name + ": device stage allocation failed");
    require(cudaMemcpy(m_device, magnetization.data(), magnetization.size() * sizeof(double),
                       cudaMemcpyHostToDevice) == cudaSuccess &&
                cudaMemset(torque_device, 0, magnetization.size() * sizeof(double)) == cudaSuccess,
            scenario.name + ": device stage initialization failed");
    auto m_view = device_view(m_device, magnetization.size(),
                              FULLMAG_FDM_GPU_TRANSPORT_POINTER_SPACE_DEVICE_READ_ONLY);
    auto torque_view = device_view(torque_device, magnetization.size(),
                                   FULLMAG_FDM_GPU_TRANSPORT_POINTER_SPACE_DEVICE_WRITE_ONLY);
    fullmag_fdm_gpu_steady_spin_solve_request_v1 request{};
    init_record(request, kChargeSpin);
    request.context_handle = created.context_handle;
    request.snapshot_handle = snapshot.snapshot_handle;
    request.accepted_sequence = snapshot.accepted_sequence;
    request.m_stage_view_ptr = reinterpret_cast<uint64_t>(&m_view);
    request.torque_view_ptr = reinterpret_cast<uint64_t>(&torque_view);
    request.solver_policy =
        FULLMAG_FDM_GPU_TRANSPORT_SPIN_SOLVER_POLICY_RESTARTED_GMRES_COMPONENT_AMG_V1;
    request.attempt_id = 53;
    request.stage_id = 59;
    request.source_revision = descriptor.source_revision;
    request.operator_revision = formula.spin_operator_revision;
    request.relative_tolerance = 1.0e-10;
    request.max_iterations = 4000;
    GpuResult output;
    init_record(output.diagnostics, kChargeSpin);
    require(fullmag_fdm_gpu_transport_solve_steady_spin_v1(&request, &output.diagnostics) ==
                FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK,
            scenario.name + ": GPU spin solve failed");
    require(output.diagnostics.reason == FULLMAG_FDM_GPU_TRANSPORT_CONVERGENCE_CONVERGED,
            scenario.name + ": GPU spin solve returned OK without convergence");
    require(output.diagnostics.transfer_count > 0 &&
                output.diagnostics.transfer_bytes > 0 &&
                output.diagnostics.transfer_bytes <= 4096,
            scenario.name +
                ": GPU spin solve did not publish its bounded control-transfer budget");
    output.mu = readback(created.context_handle, snapshot,
                         FULLMAG_FDM_GPU_TRANSPORT_ARTIFACT_FIELD_MU_S,
                         3 * cells(scenario));
    output.q = readback(created.context_handle, snapshot,
                        FULLMAG_FDM_GPU_TRANSPORT_ARTIFACT_FIELD_Q_IA,
                        3 * (face_count(scenario, 0) + face_count(scenario, 1) +
                             face_count(scenario, 2)));
    output.torque = readback(created.context_handle, snapshot,
                             FULLMAG_FDM_GPU_TRANSPORT_ARTIFACT_FIELD_TORQUE_STT,
                             3 * cells(scenario));
    output.observations = readback_observations(
        created.context_handle, snapshot, 2 * cells(scenario) + scenario.interfaces.size());
    if (scenario.name == "transparent_full_transverse_reversed_unsorted_multiple") {
        std::vector<double> llg_m(3 * cells(scenario), 0.0);
        for (uint64_t cell = 0; cell < cells(scenario); ++cell)
            for (uint32_t component = 0; component < 3; ++component)
                llg_m[3 * cell + component] = scenario.magnetization[component];
        fullmag_fdm_plan_desc llg_plan{};
        llg_plan.grid = {static_cast<uint32_t>(scenario.nx),
                         static_cast<uint32_t>(scenario.ny),
                         static_cast<uint32_t>(scenario.nz),
                         scenario.dx, scenario.dy, scenario.dz};
        llg_plan.material = {8.0e5, 0.0, 0.0, 2.211e5};
        llg_plan.precision = FULLMAG_FDM_PRECISION_DOUBLE;
        llg_plan.integrator = FULLMAG_FDM_INTEGRATOR_HEUN;
        llg_plan.initial_magnetization_xyz = llg_m.data();
        llg_plan.initial_magnetization_len = llg_m.size();
        llg_plan.stats_mode = FULLMAG_FDM_STATS_NONE;
        fullmag_fdm_backend *llg = fullmag_fdm_backend_create(&llg_plan);
        require(llg != nullptr && fullmag_fdm_backend_last_error(llg) == nullptr,
                scenario.name + ": bound LLG context create failed");
        fullmag_fdm_gpu_transport_llg_binding_v1 binding{};
        binding.abi_version = FULLMAG_FDM_GPU_TRANSPORT_ABI_V1;
        binding.struct_version = 1;
        binding.struct_size = sizeof(binding);
        binding.required_features = kChargeSpin |
            (has_mixing ? FULLMAG_FDM_GPU_TRANSPORT_FEATURE_MIXING_V2 : 0);
        binding.transport_context = created.context_handle;
        binding.charge_snapshot = snapshot.snapshot_handle;
        binding.accepted_sequence = snapshot.accepted_sequence;
        binding.source_revision = descriptor.source_revision;
        binding.operator_revision = formula.spin_operator_revision;
        binding.relative_tolerance = 1.0e-10;
        binding.max_iterations = 4000;
        require(fullmag_fdm_context_bind_gpu_transport_v1(llg, &binding) ==
                    FULLMAG_FDM_OK,
                scenario.name + ": public transport-to-LLG binding failed");
        fullmag_fdm_gpu_workspace_telemetry_v1 workspace_telemetry{};
        workspace_telemetry.abi_version =
            FULLMAG_FDM_GPU_WORKSPACE_TELEMETRY_ABI_V1;
        workspace_telemetry.struct_size = sizeof(workspace_telemetry);
        constexpr uint64_t complete_workspace_metrics =
            FULLMAG_FDM_GPU_WORKSPACE_METRIC_IDENTITY |
            FULLMAG_FDM_GPU_WORKSPACE_METRIC_ALLOCATIONS |
            FULLMAG_FDM_GPU_WORKSPACE_METRIC_FFT_PLANS |
            FULLMAG_FDM_GPU_WORKSPACE_METRIC_FOOTPRINT |
            FULLMAG_FDM_GPU_WORKSPACE_METRIC_REVISIONS;
        require(fullmag_fdm_backend_get_gpu_workspace_telemetry_v1(
                    llg, &workspace_telemetry) == FULLMAG_FDM_OK &&
                    workspace_telemetry.setup_complete == 1 &&
                    workspace_telemetry.accounting_valid == 1 &&
                    workspace_telemetry.metric_valid_mask ==
                        complete_workspace_metrics &&
                    workspace_telemetry.setup_device_allocation_count > 0 &&
                    workspace_telemetry.setup_device_allocation_bytes > 0 &&
                    workspace_telemetry.total_device_allocation_count ==
                        workspace_telemetry.setup_device_allocation_count &&
                    workspace_telemetry.total_device_allocation_bytes ==
                        workspace_telemetry.setup_device_allocation_bytes &&
                    workspace_telemetry.step_device_allocation_count == 0 &&
                    workspace_telemetry.step_device_allocation_bytes == 0 &&
                    workspace_telemetry.step_fft_plan_creation_count == 0 &&
                    workspace_telemetry.workspace_bytes <=
                        workspace_telemetry.peak_vram_bytes &&
                    workspace_telemetry.prepared_fft_workspace_count <=
                        workspace_telemetry.total_fft_plan_creation_count,
                scenario.name +
                    ": transport binding invalidated strict-compatible LLG workspace telemetry");
        require(fullmag_fdm_context_bind_gpu_transport_v1(llg, &binding) ==
                    FULLMAG_FDM_ERR_INVALID,
                scenario.name + ": duplicate bind was not rejected");
        fullmag_fdm_backend *second_llg = fullmag_fdm_backend_create(&llg_plan);
        require(second_llg != nullptr &&
                    fullmag_fdm_backend_last_error(second_llg) == nullptr,
                scenario.name + ": second bound LLG context create failed");
        require(fullmag_fdm_context_bind_gpu_transport_v1(second_llg, &binding) ==
                    FULLMAG_FDM_ERR_INVALID,
                scenario.name + ": second LLG owner claimed the same transport slot");
        require(fullmag_fdm_gpu_charge_snapshot_destroy_v1(snapshot.snapshot_handle) ==
                    FULLMAG_FDM_GPU_TRANSPORT_ERROR_INVALID_STATE,
                scenario.name + ": claimed snapshot was destroyed");
        require(fullmag_fdm_context_unbind_gpu_transport_v1(llg) ==
                    FULLMAG_FDM_OK,
                scenario.name + ": owner could not release claim after rejected bind");
        require(fullmag_fdm_context_bind_gpu_transport_v1(llg, &binding) ==
                    FULLMAG_FDM_OK,
                scenario.name + ": owner could not reacquire claim after rejected bind");
        fullmag_fdm_step_stats llg_stats{};
        for (const auto &[fault, label] : {
                 std::pair{kFaultKernelLaunch, "kernel launch"},
                 std::pair{kFaultEventRecord, "completion event record"},
                 std::pair{kFaultEventSync, "completion event sync"}}) {
            require(fullmag_fdm_gpu_transport_test_set_llg_completion_fault_v1(
                        created.context_handle, fault) ==
                        FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK,
                    scenario.name + ": could not inject " + label + " failure");
            require(fullmag_fdm_backend_step(llg, 1.0e-18, &llg_stats) ==
                        FULLMAG_FDM_ERR_CUDA,
                    scenario.name + ": " + label + " failure was accepted");
            const auto failed_receipt = query_execution_receipt(llg, scenario.name);
            require((failed_receipt.executed_device_operator_mask &
                         FULLMAG_FDM_OPERATOR_GPU_TRANSPORT) == 0,
                    scenario.name + ": " + label +
                        " failure published executed GPU transport");
            require(fullmag_fdm_context_unbind_gpu_transport_v1(llg) ==
                        FULLMAG_FDM_OK,
                    scenario.name + ": " + label +
                        " failure left transport storage pinned");
            require(fullmag_fdm_context_bind_gpu_transport_v1(llg, &binding) ==
                        FULLMAG_FDM_OK,
                    scenario.name + ": could not rebind after " + label + " failure");
        }

        require(fullmag_fdm_gpu_transport_test_set_llg_completion_fault_v1(
                    created.context_handle, kFaultPrimaryAndFallbackDrain) ==
                    FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK,
                scenario.name + ": could not inject primary plus fallback drain failure");
        require(fullmag_fdm_backend_step(llg, 1.0e-18, &llg_stats) ==
                    FULLMAG_FDM_ERR_CUDA,
                scenario.name + ": unconfirmed drain failure was accepted");
        require(fullmag_fdm_context_unbind_gpu_transport_v1(llg) ==
                    FULLMAG_FDM_ERR_INVALID,
                scenario.name + ": unbind released an unconfirmed in-flight torque");
        require(fullmag_fdm_gpu_charge_snapshot_destroy_v1(snapshot.snapshot_handle) ==
                    FULLMAG_FDM_GPU_TRANSPORT_ERROR_INVALID_STATE,
                scenario.name + ": snapshot teardown ignored unconfirmed drain");
        require(fullmag_fdm_gpu_transport_context_destroy_v1(created.context_handle) ==
                    FULLMAG_FDM_GPU_TRANSPORT_ERROR_INVALID_STATE,
                scenario.name + ": context teardown ignored unconfirmed drain");
        require(fullmag_fdm_gpu_transport_test_retry_llg_drain_v1(
                    created.context_handle) ==
                    FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK,
                scenario.name + ": subsequent explicit torque drain failed");
        require(fullmag_fdm_context_unbind_gpu_transport_v1(llg) ==
                    FULLMAG_FDM_OK,
                scenario.name + ": owner could not unbind after confirmed drain");
        require(fullmag_fdm_context_bind_gpu_transport_v1(llg, &binding) ==
                    FULLMAG_FDM_OK,
                scenario.name + ": owner could not rebind after confirmed drain");

        require(fullmag_fdm_gpu_transport_test_set_llg_completion_fault_v1(
                    created.context_handle, kFaultHoldInFlight) ==
                    FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK,
                scenario.name + ": could not arm in-flight hold");
        const uint64_t hold_start_cursor = latest_telemetry_cursor(created.context_handle);
        int held_step_status = FULLMAG_FDM_OK;
        std::thread held_step([&] {
            held_step_status = fullmag_fdm_backend_step(llg, 1.0e-18, &llg_stats);
        });
        const auto hold_deadline =
            std::chrono::steady_clock::now() + std::chrono::seconds(10);
        uint32_t hold_reached = 0;
        while (std::chrono::steady_clock::now() < hold_deadline) {
            require(fullmag_fdm_gpu_transport_test_llg_hold_state_v1(
                        created.context_handle, &hold_reached) ==
                        FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK,
                    scenario.name + ": in-flight hold query failed");
            if (hold_reached != 0) break;
            std::this_thread::yield();
        }
        require(hold_reached != 0,
                scenario.name + ": transport RHS did not reach the in-flight hold");
        std::array<fullmag_fdm_gpu_transport_telemetry_v1, 16> held_stage_records{};
        uint64_t held_stage_count = 0;
        require(fullmag_fdm_gpu_transport_query_telemetry_v1(
                    created.context_handle, hold_start_cursor, held_stage_records.data(),
                    held_stage_records.size(), &held_stage_count) ==
                    FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK &&
                    held_stage_count != 0,
                scenario.name + ": in-flight transport audit is missing");
        const auto &held_stage = held_stage_records[held_stage_count - 1];
        require(held_stage.reason == FULLMAG_FDM_GPU_TRANSPORT_TELEMETRY_REASON_SOLVED_TRANSPORT_RHS,
                scenario.name + ": in-flight transport attempt did not solve its RHS");
        auto competing_request = request;
        competing_request.attempt_id = held_stage.attempt_id;
        competing_request.stage_id = held_stage.stage_id;
        fullmag_fdm_gpu_steady_spin_solve_result_v1 competing_result{};
        init_record(competing_result, kChargeSpin);
        require(fullmag_fdm_gpu_transport_solve_steady_spin_v1(
                    &competing_request, &competing_result) ==
                    FULLMAG_FDM_GPU_TRANSPORT_ERROR_INVALID_STATE,
                scenario.name + ": standalone spin solve entered a bound LLG transaction");
        require(fullmag_fdm_context_unbind_gpu_transport_v1(llg) ==
                    FULLMAG_FDM_ERR_INVALID,
                scenario.name + ": unbind succeeded while torque storage was in flight");
        require(fullmag_fdm_gpu_charge_snapshot_destroy_v1(snapshot.snapshot_handle) ==
                    FULLMAG_FDM_GPU_TRANSPORT_ERROR_INVALID_STATE,
                scenario.name + ": snapshot destroy succeeded while torque was in flight");
        require(fullmag_fdm_gpu_transport_context_destroy_v1(created.context_handle) ==
                    FULLMAG_FDM_GPU_TRANSPORT_ERROR_INVALID_STATE,
                scenario.name + ": transport context destroy succeeded while torque was in flight");
        require(fullmag_fdm_gpu_transport_test_release_llg_hold_v1(
                    created.context_handle) == FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK,
                scenario.name + ": in-flight hold release failed");
        held_step.join();
        require(held_step_status == FULLMAG_FDM_OK,
                scenario.name + ": held transport step did not finish after release: " +
                    (fullmag_fdm_backend_last_error(llg) == nullptr
                        ? std::string("no diagnostic")
                        : std::string(fullmag_fdm_backend_last_error(llg))));
        const auto successful_receipt = query_execution_receipt(llg, scenario.name);
        require((successful_receipt.executed_device_operator_mask &
                     FULLMAG_FDM_OPERATOR_GPU_TRANSPORT) != 0,
                scenario.name + ": successful transport step did not commit execution");
        require(fullmag_fdm_context_unbind_gpu_transport_v1(llg) ==
                    FULLMAG_FDM_OK,
                scenario.name + ": held Heun owner could not release claim");
        fullmag_fdm_backend_destroy(llg);
        llg = fullmag_fdm_backend_create(&llg_plan);
        require(llg != nullptr && fullmag_fdm_backend_last_error(llg) == nullptr &&
                    fullmag_fdm_context_bind_gpu_transport_v1(llg, &binding) ==
                        FULLMAG_FDM_OK,
                scenario.name + ": fresh synchronous Heun create/bind failed");
        // Fresh and retry now use the same synchronous public step path.  The
        // threaded held step above proves lifecycle only and is not a numeric
        // baseline.
        require(fullmag_fdm_gpu_transport_test_fail_llg_stage_v1(
                    created.context_handle, 1, 3) ==
                    FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK,
                scenario.name + ": Heun baseline reset injection failed");
        require(fullmag_fdm_backend_step(llg, 1.0e-18, &llg_stats) ==
                    FULLMAG_FDM_ERR_CUDA,
                scenario.name + ": Heun baseline reset attempt was accepted");
        require(fullmag_fdm_context_unbind_gpu_transport_v1(llg) ==
                    FULLMAG_FDM_OK,
                scenario.name + ": Heun baseline reset owner could not release claim");
        fullmag_fdm_backend_destroy(llg);
        llg = fullmag_fdm_backend_create(&llg_plan);
        require(llg != nullptr && fullmag_fdm_backend_last_error(llg) == nullptr &&
                    fullmag_fdm_context_bind_gpu_transport_v1(llg, &binding) ==
                        FULLMAG_FDM_OK,
                scenario.name + ": fresh synchronous Heun recreate/bind failed");
        const SpinAudit heun_before_fresh = spin_audit(created.context_handle);
        const uint64_t heun_telemetry_cursor =
            latest_telemetry_cursor(created.context_handle);
        require(fullmag_fdm_backend_step(llg, 1.0e-18, &llg_stats) ==
                    FULLMAG_FDM_OK,
                scenario.name + ": fresh synchronous Heun step failed");
        require_llg_stage_transfer_audit(
            scenario.name, created.context_handle, heun_telemetry_cursor,
            cells(scenario), 3);
        const SpinAudit heun_after_fresh = spin_audit(created.context_handle);
        const std::vector<double> heun_fresh_m = read_llg_m(llg, cells(scenario));
        const auto heun_receipt_before_final_artifact_readbacks =
            query_execution_receipt(llg, scenario.name);
        const std::vector<double> heun_fresh_mu = readback(
            created.context_handle, snapshot,
            FULLMAG_FDM_GPU_TRANSPORT_ARTIFACT_FIELD_MU_S, 3 * cells(scenario));
        const std::vector<double> heun_fresh_torque = readback(
            created.context_handle, snapshot,
            FULLMAG_FDM_GPU_TRANSPORT_ARTIFACT_FIELD_TORQUE_STT,
            3 * cells(scenario));
        const auto heun_fresh_observations = readback_observations(
            created.context_handle, snapshot,
            2 * cells(scenario) + scenario.interfaces.size());
        require(fullmag_fdm_context_unbind_gpu_transport_v1(llg) ==
                    FULLMAG_FDM_OK,
                scenario.name + ": fresh Heun owner could not release claim");
        const auto heun_receipt_after_final_artifact_readbacks =
            query_execution_receipt(llg, scenario.name);
        fullmag_fdm_local_pipeline_telemetry_v1 final_pipeline{};
        final_pipeline.abi_version = FULLMAG_FDM_LOCAL_PIPELINE_TELEMETRY_ABI_V1;
        final_pipeline.struct_size = sizeof(final_pipeline);
        require(fullmag_fdm_backend_get_local_pipeline_telemetry_v1(
                    llg, &final_pipeline) == FULLMAG_FDM_OK &&
                    final_pipeline.required_operator_mask ==
                        heun_receipt_after_final_artifact_readbacks.required_operator_mask &&
                    (final_pipeline.required_operator_mask &
                     FULLMAG_FDM_OPERATOR_GPU_TRANSPORT) != 0,
                scenario.name + ": final strict pipeline identity lost the executed transport operator");
        require(heun_receipt_after_final_artifact_readbacks
                        .observation_full_vector_d2h_count >
                    heun_receipt_before_final_artifact_readbacks
                        .observation_full_vector_d2h_count,
                scenario.name +
                    ": authenticated unbind omitted final cadence-authorized artifact D2H");
        fullmag_fdm_backend_destroy(llg);
        llg = fullmag_fdm_backend_create(&llg_plan);
        require(llg != nullptr && fullmag_fdm_backend_last_error(llg) == nullptr &&
                    fullmag_fdm_context_bind_gpu_transport_v1(llg, &binding) ==
                        FULLMAG_FDM_OK,
                scenario.name + ": retry Heun context create/bind failed");
        const std::vector<double> accepted_mu_before_fault = readback(
            created.context_handle, snapshot,
            FULLMAG_FDM_GPU_TRANSPORT_ARTIFACT_FIELD_MU_S,
            3 * cells(scenario));
        const std::vector<double> accepted_m_before_fault =
            read_llg_m(llg, cells(scenario));
        uint64_t hierarchy_builds = 0, hierarchy_hits = 0, amg_applies = 0;
        uint64_t host_fallbacks = 0, fine_unknowns = 0, coarse_unknowns = 0;
        uint64_t accepted_commits = 0, failed_rollbacks = 0;
        uint32_t hierarchy_levels = 0;
        uint8_t hierarchy_digest[32]{};
        require(fullmag_fdm_gpu_transport_test_spin_audit_v1(
                    created.context_handle, &hierarchy_builds, &hierarchy_hits,
                    &amg_applies, &host_fallbacks, &fine_unknowns,
                    &coarse_unknowns, &hierarchy_levels, hierarchy_digest,
                    &accepted_commits, &failed_rollbacks) ==
                    FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK,
                scenario.name + ": pre-fault spin audit failed");
        const uint64_t accepted_commits_before_fault = accepted_commits;
        const uint64_t failed_rollbacks_before_fault = failed_rollbacks;
        const auto accepted_audit_before_fault = std::make_tuple(
            hierarchy_builds, hierarchy_hits, amg_applies, host_fallbacks,
            fine_unknowns, coarse_unknowns, hierarchy_levels);
        std::array<uint8_t, 32> digest_before_fault{};
        std::memcpy(digest_before_fault.data(), hierarchy_digest, 32);
        require(fullmag_fdm_gpu_transport_test_fail_llg_stage_v1(
                    created.context_handle, 1, 3) ==
                    FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK,
                scenario.name + ": late-stage failure injection failed");
        require(fullmag_fdm_backend_step(llg, 1.0e-18, &llg_stats) ==
                    FULLMAG_FDM_ERR_CUDA,
                scenario.name + ": late-stage failure was accepted");
        const std::vector<double> accepted_mu_after_fault = readback(
            created.context_handle, snapshot,
            FULLMAG_FDM_GPU_TRANSPORT_ARTIFACT_FIELD_MU_S,
            3 * cells(scenario));
        require(accepted_mu_after_fault == accepted_mu_before_fault,
                scenario.name + ": rejected step changed accepted spin state");
        require_vectors_identical(scenario.name + ": rejected Heun m rollback",
            read_llg_m(llg, cells(scenario)), accepted_m_before_fault);
        require(fullmag_fdm_gpu_transport_test_spin_audit_v1(
                    created.context_handle, &hierarchy_builds, &hierarchy_hits,
                    &amg_applies, &host_fallbacks, &fine_unknowns,
                    &coarse_unknowns, &hierarchy_levels, hierarchy_digest,
                    &accepted_commits, &failed_rollbacks) ==
                    FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK,
                scenario.name + ": post-fault spin audit failed");
        require(accepted_commits == accepted_commits_before_fault,
                scenario.name + ": rejected step incremented accepted spin commits");
        require(failed_rollbacks == failed_rollbacks_before_fault + 1,
                scenario.name + ": rejected step did not record exactly one rollback");
        require(std::make_tuple(hierarchy_builds, hierarchy_hits, amg_applies,
                    host_fallbacks, fine_unknowns, coarse_unknowns,
                    hierarchy_levels) ==
                    accepted_audit_before_fault &&
                    std::memcmp(hierarchy_digest, digest_before_fault.data(), 32) == 0,
                scenario.name + ": rejected step changed accepted spin audit counters");
        const SpinAudit heun_before_retry = spin_audit(created.context_handle);
        const int llg_step_status =
            fullmag_fdm_backend_step(llg, 1.0e-18, &llg_stats);
        require(llg_step_status == FULLMAG_FDM_OK,
                scenario.name + ": public bound Heun step failed: " +
                    (fullmag_fdm_backend_last_error(llg) == nullptr
                         ? std::string("no diagnostic")
                         : fullmag_fdm_backend_last_error(llg)));
        const SpinAudit heun_after_retry = spin_audit(created.context_handle);
        require_vectors_identical(scenario.name + ": Heun retry m",
            read_llg_m(llg, cells(scenario)), heun_fresh_m);
        require_vectors_identical(scenario.name + ": Heun retry mu_s",
            readback(created.context_handle, snapshot,
                    FULLMAG_FDM_GPU_TRANSPORT_ARTIFACT_FIELD_MU_S,
                    3 * cells(scenario)), heun_fresh_mu);
        require_vectors_identical(scenario.name + ": Heun retry torque",
            readback(created.context_handle, snapshot,
                    FULLMAG_FDM_GPU_TRANSPORT_ARTIFACT_FIELD_TORQUE_STT,
                    3 * cells(scenario)), heun_fresh_torque);
        require_observations_equal(
            scenario.name + ": Heun retry",
            readback_observations(created.context_handle, snapshot,
                2 * cells(scenario) + scenario.interfaces.size()),
            heun_fresh_observations);
        require_retry_matches_fresh(
            scenario.name + ": Heun retry", heun_before_fresh,
            heun_after_fresh, heun_before_retry, heun_after_retry);
        require(fullmag_fdm_context_unbind_gpu_transport_v1(llg) ==
                    FULLMAG_FDM_OK,
                scenario.name + ": Heun owner could not release claim");
        fullmag_fdm_backend_destroy(llg);

        llg_plan.integrator = FULLMAG_FDM_INTEGRATOR_RK23;
        llg_plan.adaptive_max_error = 1.0e-8;
        llg_plan.adaptive_dt_min = 1.0e-22;
        fullmag_fdm_backend *rk23_llg = fullmag_fdm_backend_create(&llg_plan);
        require(rk23_llg != nullptr &&
                    fullmag_fdm_backend_last_error(rk23_llg) == nullptr,
                scenario.name + ": bound RK23 LLG context create failed");
        struct BindFromInterruptPoll {
            fullmag_fdm_backend *backend;
            const fullmag_fdm_gpu_transport_llg_binding_v1 *binding;
            int status = FULLMAG_FDM_OK;
        } attempted_bind{rk23_llg, &binding};
        const auto poll_and_bind = [](void *data) {
            auto &attempt = *static_cast<BindFromInterruptPoll *>(data);
            attempt.status = fullmag_fdm_context_bind_gpu_transport_v1(
                attempt.backend, attempt.binding);
            return 1;
        };
        require(fullmag_fdm_backend_set_interrupt_poll(rk23_llg, poll_and_bind,
                                                      &attempted_bind) == FULLMAG_FDM_OK,
                scenario.name + ": adaptive preflight interrupt setup failed");
        fullmag_fdm_adaptive_batch_step_v1 interrupted_step{};
        uint32_t interrupted_count = 0;
        require(fullmag_fdm_backend_step_adaptive_batch_v1(
                    rk23_llg, 1.0e-18, 2.0e-18, 1, &interrupted_step, 1,
                    &interrupted_count) == FULLMAG_FDM_ERR_INTERRUPTED &&
                    interrupted_count == 0 && attempted_bind.status == FULLMAG_FDM_ERR_INVALID,
                scenario.name + ": adaptive preflight allowed reentrant transport binding");
        require(fullmag_fdm_backend_set_interrupt_poll(rk23_llg, nullptr, nullptr) ==
                    FULLMAG_FDM_OK,
                scenario.name + ": adaptive preflight interrupt cleanup failed");
        require(fullmag_fdm_context_bind_gpu_transport_v1(rk23_llg, &binding) ==
                    FULLMAG_FDM_OK,
                scenario.name + ": public RK23 transport binding failed");
        const SpinAudit adaptive_before = spin_audit(created.context_handle);
        uint64_t sparse_releases_before = 0, trial_resets_before = 0;
        require(fullmag_fdm_gpu_transport_test_retry_reset_audit_v1(
                    created.context_handle, &sparse_releases_before,
                    &trial_resets_before) ==
                    FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK,
                scenario.name + ": retry reset audit readback failed");
        require(fullmag_fdm_test_force_gpu_transport_adaptive_retry(rk23_llg) ==
                    FULLMAG_FDM_OK,
                scenario.name + ": force adaptive retry setup failed");
        require(fullmag_fdm_backend_step(rk23_llg, 1.0e-18, &llg_stats) ==
                    FULLMAG_FDM_OK,
                scenario.name + ": public RK23 retry step failed");
        const SpinAudit adaptive_after = spin_audit(created.context_handle);
        uint64_t sparse_releases_after = 0, trial_resets_after = 0;
        require(fullmag_fdm_gpu_transport_test_retry_reset_audit_v1(
                    created.context_handle, &sparse_releases_after,
                    &trial_resets_after) ==
                    FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK,
                scenario.name + ": post-retry reset audit readback failed");
        require(adaptive_after.failed_rollbacks ==
                    adaptive_before.failed_rollbacks + 1 &&
                    adaptive_after.accepted_commits ==
                    adaptive_before.accepted_commits + 1,
                scenario.name +
                    ": adaptive retry did not discard exactly one public trial");
        require(sparse_releases_after == 1 && trial_resets_after == 1,
                scenario.name +
                    ": adaptive retry did not release sparse state and reset trial metadata");
        require(fullmag_fdm_context_unbind_gpu_transport_v1(rk23_llg) ==
                    FULLMAG_FDM_OK,
                scenario.name + ": RK23 owner could not release claim");
        fullmag_fdm_backend_destroy(rk23_llg);

        // Independent LLG owners need complete telemetry from their transport
        // context. Start each scenario before its ring buffer can wrap.
        const auto reset_transport = [&] {
            require(fullmag_fdm_gpu_charge_snapshot_destroy_v1(snapshot.snapshot_handle) ==
                        FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK &&
                    fullmag_fdm_gpu_transport_context_destroy_v1(created.context_handle) ==
                        FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK,
                    scenario.name + ": retiring the test transport context failed");
            created = {};
            init_record(created, create_features);
            require(fullmag_fdm_gpu_transport_context_create_v1(&create, &created) ==
                        FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK,
                    scenario.name + ": creating a fresh test transport context failed");
            snapshot = prepare_charge_snapshot(created.context_handle);
            binding.transport_context = created.context_handle;
            binding.charge_snapshot = snapshot.snapshot_handle;
            binding.accepted_sequence = snapshot.accepted_sequence;
        };
        reset_transport();
        llg_plan.integrator = FULLMAG_FDM_INTEGRATOR_RK4;
        llg_plan.adaptive_max_error = 0.0;
        llg_plan.adaptive_dt_min = 0.0;
        fullmag_fdm_backend *rk4_llg = fullmag_fdm_backend_create(&llg_plan);
        require(rk4_llg != nullptr &&
                    fullmag_fdm_backend_last_error(rk4_llg) == nullptr,
                scenario.name + ": bound RK4 LLG context create failed");
        require(fullmag_fdm_context_bind_gpu_transport_v1(rk4_llg, &binding) ==
                    FULLMAG_FDM_OK,
                scenario.name + ": public RK4 transport binding failed");
        // Start the fresh RK4 baseline and the retry from the same empty sparse
        // cache state.  A rejected disposable attempt exercises the public
        // rollback path instead of reaching into transport internals.
        require(fullmag_fdm_gpu_transport_test_fail_llg_stage_v1(
                    created.context_handle, 1, 5) ==
                    FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK,
                scenario.name + ": RK4 baseline reset injection failed");
        require(fullmag_fdm_backend_step(rk4_llg, 1.0e-18, &llg_stats) ==
                    FULLMAG_FDM_ERR_CUDA,
                scenario.name + ": RK4 baseline reset attempt was accepted");
        require(fullmag_fdm_context_unbind_gpu_transport_v1(rk4_llg) ==
                    FULLMAG_FDM_OK,
                scenario.name + ": RK4 baseline reset owner could not release claim");
        fullmag_fdm_backend_destroy(rk4_llg);
        rk4_llg = fullmag_fdm_backend_create(&llg_plan);
        require(rk4_llg != nullptr &&
                    fullmag_fdm_backend_last_error(rk4_llg) == nullptr &&
                    fullmag_fdm_context_bind_gpu_transport_v1(rk4_llg, &binding) ==
                        FULLMAG_FDM_OK,
                scenario.name + ": fresh RK4 context create/bind failed");
        const SpinAudit rk4_before_fresh = spin_audit(created.context_handle);
        require(fullmag_fdm_backend_step(rk4_llg, 1.0e-18, &llg_stats) ==
                    FULLMAG_FDM_OK,
                scenario.name + ": fresh RK4 baseline step failed");
        const SpinAudit rk4_after_fresh = spin_audit(created.context_handle);
        const std::vector<double> rk4_fresh_m = read_llg_m(rk4_llg, cells(scenario));
        require_bound_spin_checkpoint(
            created.context_handle, snapshot, descriptor.descriptor_digest);
        const std::vector<double> rk4_fresh_mu = readback(
            created.context_handle, snapshot,
            FULLMAG_FDM_GPU_TRANSPORT_ARTIFACT_FIELD_MU_S, 3 * cells(scenario));
        const std::vector<double> rk4_fresh_torque = readback(
            created.context_handle, snapshot,
            FULLMAG_FDM_GPU_TRANSPORT_ARTIFACT_FIELD_TORQUE_STT,
            3 * cells(scenario));
        const auto rk4_fresh_observations = readback_observations(
            created.context_handle, snapshot,
            2 * cells(scenario) + scenario.interfaces.size());
        require(fullmag_fdm_context_unbind_gpu_transport_v1(rk4_llg) ==
                    FULLMAG_FDM_OK,
                scenario.name + ": fresh RK4 owner could not release claim");
        fullmag_fdm_backend_destroy(rk4_llg);
        rk4_llg = fullmag_fdm_backend_create(&llg_plan);
        require(rk4_llg != nullptr &&
                    fullmag_fdm_backend_last_error(rk4_llg) == nullptr &&
                    fullmag_fdm_context_bind_gpu_transport_v1(rk4_llg, &binding) ==
                        FULLMAG_FDM_OK,
                scenario.name + ": retry RK4 context create/bind failed");
        const SpinAudit rk4_before_fault = spin_audit(created.context_handle);
        const std::vector<double> accepted_mu_before_rk4_fault = readback(
            created.context_handle, snapshot,
            FULLMAG_FDM_GPU_TRANSPORT_ARTIFACT_FIELD_MU_S,
            3 * cells(scenario));
        const std::vector<double> accepted_m_before_rk4_fault =
            read_llg_m(rk4_llg, cells(scenario));
        require(fullmag_fdm_gpu_transport_test_fail_llg_stage_v1(
                    created.context_handle, 1, 5) ==
                    FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK,
                scenario.name + ": RK4 late-stage failure injection failed");
        require(fullmag_fdm_backend_step(rk4_llg, 1.0e-18, &llg_stats) ==
                    FULLMAG_FDM_ERR_CUDA,
                scenario.name + ": RK4 late-stage failure was accepted");
        require(readback(created.context_handle, snapshot,
                    FULLMAG_FDM_GPU_TRANSPORT_ARTIFACT_FIELD_MU_S,
                    3 * cells(scenario)) == accepted_mu_before_rk4_fault,
                scenario.name + ": rejected RK4 step changed accepted spin state");
        require_vectors_identical(scenario.name + ": rejected RK4 m rollback",
            read_llg_m(rk4_llg, cells(scenario)), accepted_m_before_rk4_fault);
        const SpinAudit rk4_after_fault = spin_audit(created.context_handle);
        require(rk4_after_fault.accepted_commits ==
                    rk4_before_fault.accepted_commits &&
                    rk4_after_fault.failed_rollbacks ==
                        rk4_before_fault.failed_rollbacks + 1,
                scenario.name + ": RK4 rollback counters are not transactional");
        require(rk4_after_fault.hierarchy_builds ==
                    rk4_before_fault.hierarchy_builds &&
                    rk4_after_fault.hierarchy_hits ==
                        rk4_before_fault.hierarchy_hits &&
                    rk4_after_fault.amg_applies == rk4_before_fault.amg_applies &&
                    rk4_after_fault.host_fallbacks ==
                        rk4_before_fault.host_fallbacks &&
                    rk4_after_fault.fine_unknowns ==
                        rk4_before_fault.fine_unknowns &&
                    rk4_after_fault.coarse_unknowns ==
                        rk4_before_fault.coarse_unknowns &&
                    rk4_after_fault.hierarchy_levels ==
                        rk4_before_fault.hierarchy_levels &&
                    rk4_after_fault.hierarchy_digest ==
                        rk4_before_fault.hierarchy_digest,
                scenario.name + ": rejected RK4 step changed accepted spin audit counters");
        const SpinAudit rk4_before_retry = spin_audit(created.context_handle);
        require(fullmag_fdm_backend_step(rk4_llg, 1.0e-18, &llg_stats) ==
                    FULLMAG_FDM_OK,
                scenario.name + ": RK4 retry after rollback failed");
        const SpinAudit rk4_after_retry = spin_audit(created.context_handle);
        require_vectors_identical(scenario.name + ": RK4 retry m",
            read_llg_m(rk4_llg, cells(scenario)), rk4_fresh_m);
        require_vectors_identical(scenario.name + ": RK4 retry mu_s",
            readback(created.context_handle, snapshot,
                    FULLMAG_FDM_GPU_TRANSPORT_ARTIFACT_FIELD_MU_S,
                    3 * cells(scenario)), rk4_fresh_mu);
        require_vectors_identical(scenario.name + ": RK4 retry torque",
            readback(created.context_handle, snapshot,
                    FULLMAG_FDM_GPU_TRANSPORT_ARTIFACT_FIELD_TORQUE_STT,
                    3 * cells(scenario)), rk4_fresh_torque);
        require_observations_equal(
            scenario.name + ": RK4 retry",
            readback_observations(created.context_handle, snapshot,
                2 * cells(scenario) + scenario.interfaces.size()),
            rk4_fresh_observations);
        require_retry_matches_fresh(
            scenario.name + ": RK4 retry", rk4_before_fresh,
            rk4_after_fresh, rk4_before_retry, rk4_after_retry);
        // Owner teardown must release the exact claim before its CUDA state
        // disappears, allowing a different LLG context to claim the slot.
        fullmag_fdm_backend_destroy(rk4_llg);
        require(fullmag_fdm_context_bind_gpu_transport_v1(second_llg, &binding) ==
                    FULLMAG_FDM_OK,
                scenario.name + ": owner teardown did not release the exact claim");
        require(fullmag_fdm_context_unbind_gpu_transport_v1(second_llg) ==
                    FULLMAG_FDM_OK,
                scenario.name + ": public transport-to-LLG unbind failed");
        require(fullmag_fdm_context_unbind_gpu_transport_v1(second_llg) ==
                    FULLMAG_FDM_ERR_INVALID,
                scenario.name + ": public unbind accepted a missing/zero claim");
        fullmag_fdm_backend_destroy(second_llg);

        reset_transport();
        rk4_llg = fullmag_fdm_backend_create(&llg_plan);
        require(rk4_llg != nullptr &&
                    fullmag_fdm_context_bind_gpu_transport_v1(rk4_llg, &binding) ==
                        FULLMAG_FDM_OK &&
                    fullmag_fdm_backend_step(rk4_llg, 1.0e-18, &llg_stats) ==
                        FULLMAG_FDM_OK,
                scenario.name + ": checkpoint prefix step failed");
        const bool nonzero_seed = std::any_of(
            rk4_fresh_mu.begin(), rk4_fresh_mu.end(),
            [](double component) { return component != 0.0; });
        verify_bound_rk4_checkpoint_continuation(
            rk4_llg, llg_plan, create, descriptor, binding, snapshot, cells(scenario),
            nonzero_seed);
        fullmag_fdm_backend_destroy(rk4_llg);

        // Verify Opt 2 FSAL stage-5 -> stage-1 torque reuse: exact bit parity,
        // rebind invalidation, upload_magnetization invalidation (both FSAL
        // and accepted warm seed), and rollback/retry invalidation.
        {
            constexpr double fsal_dt = 1.0e-18;
            reset_transport();
            fullmag_fdm_backend *fsal_llg = fullmag_fdm_backend_create(&llg_plan);
            require(fsal_llg != nullptr &&
                        fullmag_fdm_context_bind_gpu_transport_v1(fsal_llg, &binding) ==
                            FULLMAG_FDM_OK,
                    scenario.name + ": FSAL RK4 setup failed");
            uint64_t fsal_cursor = latest_telemetry_cursor(created.context_handle);
            require(fullmag_fdm_backend_step(fsal_llg, fsal_dt, &llg_stats) ==
                        FULLMAG_FDM_OK &&
                        query_torque_fsal_hits(created.context_handle) == 0,
                    scenario.name + ": cold RK4 step 1 unexpectedly hit FSAL");
            fsal_cursor = advance_telemetry_cursor(created.context_handle, fsal_cursor);
            require(fullmag_fdm_backend_step(fsal_llg, fsal_dt, &llg_stats) ==
                        FULLMAG_FDM_OK &&
                        query_torque_fsal_hits(created.context_handle) == 1,
                    scenario.name + ": warm RK4 step 2 did not hit FSAL");
            require_warm_first_rk_stage(
                created.context_handle, fsal_cursor, cells(scenario), true);
            const std::vector<double> fsal_step2_m =
                read_llg_m(fsal_llg, cells(scenario));
            const std::vector<double> fsal_step2_mu = readback(
                created.context_handle, snapshot,
                FULLMAG_FDM_GPU_TRANSPORT_ARTIFACT_FIELD_MU_S,
                3 * cells(scenario));
            const std::vector<double> fsal_step2_torque = readback(
                created.context_handle, snapshot,
                FULLMAG_FDM_GPU_TRANSPORT_ARTIFACT_FIELD_TORQUE_STT,
                3 * cells(scenario));
            require(fullmag_fdm_context_unbind_gpu_transport_v1(fsal_llg) ==
                        FULLMAG_FDM_OK,
                    scenario.name + ": FSAL RK4 unbind failed");
            fullmag_fdm_backend_destroy(fsal_llg);

            reset_transport();
            fullmag_fdm_backend *ref_llg = fullmag_fdm_backend_create(&llg_plan);
            require(ref_llg != nullptr &&
                        fullmag_fdm_context_bind_gpu_transport_v1(ref_llg, &binding) ==
                            FULLMAG_FDM_OK,
                    scenario.name + ": FSAL reference RK4 setup failed");
            uint64_t ref_cursor = latest_telemetry_cursor(created.context_handle);
            require(fullmag_fdm_backend_step(ref_llg, fsal_dt, &llg_stats) ==
                        FULLMAG_FDM_OK &&
                        query_torque_fsal_hits(created.context_handle) == 0,
                    scenario.name + ": FSAL reference step 1 failed");
            // Unbind + rebind must invalidate cached FSAL torque.
            require(fullmag_fdm_context_unbind_gpu_transport_v1(ref_llg) ==
                        FULLMAG_FDM_OK &&
                        fullmag_fdm_context_bind_gpu_transport_v1(ref_llg, &binding) ==
                            FULLMAG_FDM_OK,
                    scenario.name + ": FSAL rebind invalidation setup failed");
            ref_cursor = advance_telemetry_cursor(created.context_handle, ref_cursor);
            require(fullmag_fdm_backend_step(ref_llg, fsal_dt, &llg_stats) ==
                        FULLMAG_FDM_OK &&
                        query_torque_fsal_hits(created.context_handle) == 0,
                    scenario.name + ": rebind did not invalidate FSAL torque");
            require_warm_first_rk_stage(
                created.context_handle, ref_cursor, cells(scenario), false);
            require_vectors_identical(
                scenario.name + ": FSAL vs rebind step 2 m",
                fsal_step2_m, read_llg_m(ref_llg, cells(scenario)));
            require_vectors_identical(
                scenario.name + ": FSAL vs rebind step 2 mu_s",
                fsal_step2_mu,
                readback(created.context_handle, snapshot,
                         FULLMAG_FDM_GPU_TRANSPORT_ARTIFACT_FIELD_MU_S,
                         3 * cells(scenario)));
            require_vectors_identical(
                scenario.name + ": FSAL vs rebind step 2 torque",
                fsal_step2_torque,
                readback(created.context_handle, snapshot,
                         FULLMAG_FDM_GPU_TRANSPORT_ARTIFACT_FIELD_TORQUE_STT,
                         3 * cells(scenario)));

            // Step 3 must resume FSAL after the transient rebind miss.
            ref_cursor = advance_telemetry_cursor(created.context_handle, ref_cursor);
            require(fullmag_fdm_backend_step(ref_llg, fsal_dt, &llg_stats) ==
                        FULLMAG_FDM_OK &&
                        query_torque_fsal_hits(created.context_handle) == 1,
                    scenario.name + ": FSAL did not resume after rebind");
            require_warm_first_rk_stage(
                created.context_handle, ref_cursor, cells(scenario), true);

            // Magnetization upload while bound must invalidate BOTH FSAL torque
            // AND the stale accepted spin seed via accepted_state_revision.
            std::vector<double> rotated_m(3 * cells(scenario), 0.0);
            for (uint64_t cell = 0; cell < cells(scenario); ++cell) {
                rotated_m[3 * cell + 0] = 0.6;
                rotated_m[3 * cell + 1] = 0.0;
                rotated_m[3 * cell + 2] = 0.8;
            }
            require(fullmag_fdm_backend_upload_magnetization_f64(
                        ref_llg, rotated_m.data(), rotated_m.size()) ==
                        FULLMAG_FDM_OK,
                    scenario.name + ": bound magnetization upload failed");
            ref_cursor = advance_telemetry_cursor(created.context_handle, ref_cursor);
            require(fullmag_fdm_backend_step(ref_llg, fsal_dt, &llg_stats) ==
                        FULLMAG_FDM_OK &&
                        query_torque_fsal_hits(created.context_handle) == 1,
                    scenario.name + ": magnetization upload did not invalidate FSAL");
            require_cold_first_rk_stage(
                created.context_handle, ref_cursor, cells(scenario));

            // Step 5 resumes FSAL on the newly committed rotated state.
            ref_cursor = advance_telemetry_cursor(created.context_handle, ref_cursor);
            require(fullmag_fdm_backend_step(ref_llg, fsal_dt, &llg_stats) ==
                        FULLMAG_FDM_OK &&
                        query_torque_fsal_hits(created.context_handle) == 2,
                    scenario.name + ": FSAL did not resume after magnetization upload");
            require_warm_first_rk_stage(
                created.context_handle, ref_cursor, cells(scenario), true);

            // Late-stage rollback on attempt 6 must invalidate FSAL so the
            // retry on attempt 7 misses FSAL and falls back to the accepted seed.
            require(fullmag_fdm_gpu_transport_test_fail_llg_stage_v1(
                        created.context_handle, 6, 5) ==
                        FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK,
                    scenario.name + ": FSAL rollback failure injection failed");
            require(fullmag_fdm_backend_step(ref_llg, fsal_dt, &llg_stats) ==
                        FULLMAG_FDM_ERR_CUDA &&
                        query_torque_fsal_hits(created.context_handle) == 3,
                    scenario.name + ": FSAL rollback attempt did not fail as injected");
            ref_cursor = advance_telemetry_cursor(created.context_handle, ref_cursor);
            require(fullmag_fdm_backend_step(ref_llg, fsal_dt, &llg_stats) ==
                        FULLMAG_FDM_OK &&
                        query_torque_fsal_hits(created.context_handle) == 3,
                    scenario.name + ": rollback did not invalidate FSAL on retry");
            require_warm_first_rk_stage(
                created.context_handle, ref_cursor, cells(scenario), false);

            // Step 8 resumes FSAL after the clean retry commit.
            ref_cursor = advance_telemetry_cursor(created.context_handle, ref_cursor);
            require(fullmag_fdm_backend_step(ref_llg, fsal_dt, &llg_stats) ==
                        FULLMAG_FDM_OK &&
                        query_torque_fsal_hits(created.context_handle) == 4,
                    scenario.name + ": FSAL did not resume after retry commit");
            require_warm_first_rk_stage(
                created.context_handle, ref_cursor, cells(scenario), true);

            require(fullmag_fdm_context_unbind_gpu_transport_v1(ref_llg) ==
                        FULLMAG_FDM_OK,
                    scenario.name + ": FSAL reference RK4 unbind failed");
            fullmag_fdm_backend_destroy(ref_llg);
        }
    }
    (void)cudaFree(m_device);
    (void)cudaFree(torque_device);
    require(fullmag_fdm_gpu_charge_snapshot_destroy_v1(snapshot.snapshot_handle) ==
                FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK,
            scenario.name + ": snapshot destroy failed");
    require(fullmag_fdm_gpu_transport_context_destroy_v1(created.context_handle) ==
                FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK,
            scenario.name + ": context destroy failed");
    return output;
}

std::vector<double> flatten_mu(const spin::Solution &solution) {
    std::vector<double> values(3 * solution.spin_potential_v.size());
    for (uint64_t cell = 0; cell < solution.spin_potential_v.size(); ++cell)
        for (uint32_t component = 0; component < 3; ++component)
            values[component * solution.spin_potential_v.size() + cell] =
                solution.spin_potential_v[cell][component];
    return values;
}

std::vector<double> flatten_q(const spin::Solution &solution) {
    std::vector<double> values;
    for (const auto *faces : {&solution.face_spin_current_density_a_per_m2.x,
                              &solution.face_spin_current_density_a_per_m2.y,
                              &solution.face_spin_current_density_a_per_m2.z}) {
        for (uint32_t component = 0; component < 3; ++component)
            for (const auto &face : *faces) values.push_back(face[component]);
    }
    return values;
}

std::vector<double> flatten_torque(const spin::Solution &solution) {
    std::vector<double> values(3 * solution.transport_gilbert_torque_per_s.size());
    for (uint64_t cell = 0; cell < solution.transport_gilbert_torque_per_s.size(); ++cell)
        for (uint32_t component = 0; component < 3; ++component)
            values[component * solution.transport_gilbert_torque_per_s.size() + cell] =
                solution.transport_gilbert_torque_per_s[cell][component];
    return values;
}

void compare(const std::vector<double> &gpu, const std::vector<double> &cpu,
             double absolute_tolerance, const std::string &what) {
    require(gpu.size() == cpu.size(), what + ": length mismatch");
    double artifact_scale = 0.0;
    for (uint64_t index = 0; index < gpu.size(); ++index)
        artifact_scale = std::max(
            artifact_scale, std::max(std::abs(gpu[index]), std::abs(cpu[index])));
    const double roundoff_tolerance =
        128.0 * std::numeric_limits<double>::epsilon() * artifact_scale;
    const double effective_absolute_tolerance =
        std::max(absolute_tolerance, roundoff_tolerance);
    for (uint64_t index = 0; index < gpu.size(); ++index)
        require_close(gpu[index], cpu[index], effective_absolute_tolerance,
                      what + "[" + std::to_string(index) + "]");
}

GpuResult verify_case(const Scenario &scenario) {
    const auto cpu = solve_cpu(scenario);
    const auto gpu = solve_gpu(scenario);
    require(gpu.diagnostics.local_balance <= 1.0e-9,
            scenario.name + ": local balance exceeds contract: " +
                std::to_string(gpu.diagnostics.local_balance));
    require(gpu.diagnostics.global_balance <= 1.0e-9,
            scenario.name + ": global balance exceeds contract: " +
                std::to_string(gpu.diagnostics.global_balance));
    require(gpu.diagnostics.interface_balance <= 1.0e-9,
            scenario.name + ": interface balance exceeds contract: " +
                std::to_string(gpu.diagnostics.interface_balance));
    require(gpu.diagnostics.torque_balance <= 1.0e-9,
            scenario.name + ": torque balance exceeds contract: " +
                std::to_string(gpu.diagnostics.torque_balance));
    compare(gpu.mu, flatten_mu(cpu.spin.solution), kAbsolutePotentialTolerance,
            scenario.name + ": mu_s");
    compare(gpu.q, flatten_q(cpu.spin.solution), kAbsoluteFluxTolerance,
            scenario.name + ": full Q_x/Q_y/Q_z");
    compare(gpu.torque, flatten_torque(cpu.spin.solution), kAbsoluteTorqueTolerance,
            scenario.name + ": total torque");
    if (!scenario.torque_targets.empty()) {
        for (uint64_t cell = 0; cell < cells(scenario); ++cell)
            if (scenario.torque_targets[cell] == 0)
                for (uint32_t component = 0; component < 3; ++component)
                    require(gpu.torque[component * cells(scenario) + cell] == 0.0,
                            scenario.name + ": torque escaped the FM target mask");
    }
    require(gpu.observations.size() == 2 * cells(scenario) + scenario.interfaces.size(),
            scenario.name + ": observation stream length mismatch");
    for (uint64_t cell = 0; cell < cells(scenario); ++cell) {
        const auto &reaction = gpu.observations[cell];
        require(reaction.kind == FULLMAG_FDM_GPU_TRANSPORT_SPIN_OBSERVATION_REACTION &&
                    reaction.cell_index == cell &&
                    reaction.required_features == (kSpin | kReadback),
                scenario.name + ": non-canonical reaction record");
        for (uint32_t component = 0; component < 3; ++component) {
            require_close(reaction.lane0_xyz[component],
                          cpu.spin.solution.reaction_channels[cell].spin_flip_a_per_m3[component],
                          kAbsoluteFluxTolerance, scenario.name + ": R_sf");
            require_close(reaction.lane1_xyz[component],
                          cpu.spin.solution.reaction_channels[cell].exchange_a_per_m3[component],
                          kAbsoluteFluxTolerance, scenario.name + ": R_J");
            require_close(reaction.lane2_xyz[component],
                          cpu.spin.solution.reaction_channels[cell].dephasing_a_per_m3[component],
                          kAbsoluteFluxTolerance, scenario.name + ": R_phi");
        }
        const auto &torque = gpu.observations[cells(scenario) + cell];
        require(torque.kind == FULLMAG_FDM_GPU_TRANSPORT_SPIN_OBSERVATION_TORQUE &&
                    torque.cell_index == cell,
                scenario.name + ": non-canonical torque record");
        for (uint32_t component = 0; component < 3; ++component) {
            require_close(torque.lane0_xyz[component] + torque.lane1_xyz[component],
                          torque.lane2_xyz[component], kAbsoluteTorqueTolerance,
                          scenario.name + ": decomposed torque closure");
            require_close(torque.lane2_xyz[component],
                          gpu.torque[component * cells(scenario) + cell],
                          kAbsoluteTorqueTolerance, scenario.name + ": immutable total torque");
        }
    }
    std::vector<const InterfaceSpec *> sorted_interfaces;
    sorted_interfaces.reserve(scenario.interfaces.size());
    for (const auto &interface : scenario.interfaces)
        sorted_interfaces.push_back(&interface);
    std::sort(sorted_interfaces.begin(), sorted_interfaces.end(),
              [&](const InterfaceSpec *left, const InterfaceSpec *right) {
                  return std::make_tuple(
                             left->source_id, left->topology_id, left->axis,
                             canonical_face_index(scenario, *left),
                             left->negative_cell, left->positive_cell,
                             left->from_cell, left->to_cell) <
                         std::make_tuple(
                             right->source_id, right->topology_id, right->axis,
                             canonical_face_index(scenario, *right),
                             right->negative_cell, right->positive_cell,
                             right->from_cell, right->to_cell);
              });
    for (uint64_t interface_index = 0;
         interface_index < sorted_interfaces.size(); ++interface_index) {
        const uint64_t index = 2 * cells(scenario) + interface_index;
        const auto &interface = gpu.observations[index];
        const auto &spec = *sorted_interfaces[interface_index];
        require(interface.kind == FULLMAG_FDM_GPU_TRANSPORT_SPIN_OBSERVATION_INTERFACE &&
                    interface.required_features == (kSpin | kReadback),
                scenario.name + ": non-canonical interface record");
        require(interface.source_id == spec.source_id &&
                    interface.topology_id == spec.topology_id &&
                    interface.axis == spec.axis &&
                    interface.orientation ==
                        (spec.from_cell == spec.negative_cell ? 1 : -1) &&
                    interface.canonical_face_index ==
                        canonical_face_index(scenario, spec) &&
                    interface.negative_cell == spec.negative_cell &&
                    interface.positive_cell == spec.positive_cell &&
                    interface.from_cell == spec.from_cell &&
                    interface.to_cell == spec.to_cell,
                scenario.name + ": interface identity or orientation drift");
        const auto spin_flux = std::find_if(
            cpu.spin.solution.interface_fluxes.begin(),
            cpu.spin.solution.interface_fluxes.end(),
            [&](const spin::InterfaceFluxObservation &candidate) {
                return candidate.face.axis == spec.axis &&
                       candidate.face.negative_cell == spec.negative_cell &&
                       candidate.face.positive_cell == spec.positive_cell &&
                       candidate.from_cell == spec.from_cell &&
                       candidate.to_cell == spec.to_cell;
            });
        require(spin_flux != cpu.spin.solution.interface_fluxes.end(),
                scenario.name + ": CPU interface observation missing");
        for (uint32_t component = 0; component < 3; ++component) {
            require_close(interface.lane0_xyz[component],
                          spin_flux->incoming_longitudinal_a_per_m2[component],
                          kAbsoluteFluxTolerance, scenario.name + ": interface incoming");
            require_close(interface.lane1_xyz[component],
                          spin_flux->backflow_longitudinal_a_per_m2[component],
                          kAbsoluteFluxTolerance, scenario.name + ": interface backflow");
            require_close(interface.lane2_xyz[component],
                          spin_flux->absorbed_transverse_a_per_m2[component],
                          kAbsoluteFluxTolerance, scenario.name + ": interface absorbed");
            require_close(
                interface.lane3_xyz[component],
                spin_flux->negative_cell_flux_positive_axis_a_per_m2[component],
                kAbsoluteFluxTolerance, scenario.name + ": interface negative flux");
            require_close(
                interface.lane4_xyz[component],
                spin_flux->positive_cell_flux_positive_axis_a_per_m2[component],
                kAbsoluteFluxTolerance, scenario.name + ": interface positive flux");
            require_close(interface.lane3_xyz[component] - interface.lane4_xyz[component],
                          interface.lane2_xyz[component], kAbsoluteFluxTolerance,
                          scenario.name + ": one-sided interface balance");
            require(interface.lane5_xyz[component] == 0.0,
                    scenario.name + ": unsupported SML channel is not exact zero");
        }
        if (spec.kind ==
            FULLMAG_FDM_GPU_TRANSPORT_SPIN_INTERFACE_MIXING_CONDUCTANCE_V2) {
            const auto charge_flux = std::find_if(
                cpu.charge_interfaces.begin(), cpu.charge_interfaces.end(),
                [&](const charge::ChargeInterfaceFluxObservation &candidate) {
                    return candidate.face.axis == spec.axis &&
                           candidate.face.negative_cell == spec.negative_cell &&
                           candidate.face.positive_cell == spec.positive_cell &&
                           candidate.from_cell == spec.from_cell &&
                           candidate.to_cell == spec.to_cell;
                });
            require(charge_flux != cpu.charge_interfaces.end(),
                    scenario.name + ": accepted CPU charge interface missing");
            require_close(interface.charge_from_trace_v,
                          charge_flux->from_potential_trace_v,
                          kAbsolutePotentialTolerance,
                          scenario.name + ": accepted charge from trace");
            require_close(interface.charge_to_trace_v,
                          charge_flux->to_potential_trace_v,
                          kAbsolutePotentialTolerance,
                          scenario.name + ": accepted charge to trace");
            require_close(interface.charge_delta_trace_v,
                          charge_flux->delta_potential_trace_v,
                          kAbsolutePotentialTolerance,
                          scenario.name + ": accepted charge delta trace");
        } else {
            require(interface.charge_from_trace_v == 0.0 &&
                        interface.charge_to_trace_v == 0.0 &&
                        interface.charge_delta_trace_v == 0.0,
                    scenario.name +
                        ": transparent interface carries synthetic charge traces");
        }
        require_close(interface.charge_from_trace_v - interface.charge_to_trace_v,
                      interface.charge_delta_trace_v, kAbsolutePotentialTolerance,
                      scenario.name + ": accepted charge trace closure");
    }
    for (uint64_t index = 2 * cells(scenario) + 1; index < gpu.observations.size(); ++index) {
        const auto &previous = gpu.observations[index - 1];
        const auto &current = gpu.observations[index];
        require(std::tie(previous.source_id, previous.topology_id, previous.axis,
                         previous.canonical_face_index, previous.negative_cell,
                         previous.positive_cell, previous.from_cell, previous.to_cell) <
                    std::tie(current.source_id, current.topology_id, current.axis,
                             current.canonical_face_index, current.negative_cell,
                             current.positive_cell, current.from_cell, current.to_cell),
                scenario.name + ": interface observations depend on authored order");
    }
    return gpu;
}

Scenario signed_she(double voltage) {
    Scenario scenario;
    scenario.name = voltage > 0.0 ? "direct_she_positive" : "direct_she_negative";
    scenario.nx = 3;
    scenario.nz = 4;
    scenario.left_voltage = voltage;
    scenario.spin_hall_angle = 0.15;
    scenario.spin_flip = 6.0e-9;
    return scenario;
}

Scenario volume_reaction_torque() {
    Scenario scenario;
    scenario.name = "reactions_and_volume_torque";
    scenario.nx = 3;
    scenario.left_spin_specified = true;
    scenario.right_spin_sink = true;
    scenario.left_spin_potential = {2.0e-4, -1.0e-4, 0.5e-4};
    scenario.spin_flip = 9.0e-9;
    scenario.exchange = 7.0e-9;
    scenario.dephasing = 5.0e-9;
    scenario.magnetization = {0.0, 0.0, 1.0};
    return scenario;
}

Scenario unsorted_interfaces() {
    Scenario scenario;
    scenario.name = "transparent_full_transverse_reversed_unsorted_multiple";
    scenario.nx = 4;
    scenario.dx = 1.0;
    scenario.dy = 1.0;
    scenario.dz = 1.0;
    scenario.conductivity = 5.0;
    scenario.spin_conductivity = 4.0;
    scenario.spin_flip = 8.0;
    scenario.left_voltage = 0.0;
    scenario.left_spin_specified = true;
    scenario.right_spin_sink = true;
    scenario.left_spin_potential = {2.0e-4, -1.0e-4, 0.5e-4};
    scenario.region_ids = {1, 2, 3, 4};
    scenario.torque_targets = {0, 0, 1, 1};
    scenario.interfaces = {
        {FULLMAG_FDM_GPU_TRANSPORT_SPIN_INTERFACE_MIXING_CONDUCTANCE_V2,
         0, 2, 3, 3, 2, 3.0, 1.0, 2.0, -0.5,
         {0.0, 0.0, 1.0}, 303, 3003},
        {FULLMAG_FDM_GPU_TRANSPORT_SPIN_INTERFACE_TRANSPARENT,
         0, 0, 1, 0, 1, 0.0, 0.0, 0.0, 0.0,
         {0.0, 0.0, 1.0}, 101, 1001},
        {FULLMAG_FDM_GPU_TRANSPORT_SPIN_INTERFACE_MIXING_CONDUCTANCE_V2,
         0, 1, 2, 1, 2, 0.0, 0.0, 1.5, 0.25,
         {0.0, 0.0, 1.0}, 202, 2002},
    };
    return scenario;
}

void verify_opt4_zline_preconditioner_audit() {
    namespace sp = fullmag::fdm::gpu::transport::spin::sparse;
    constexpr uint64_t nx = 16, ny = 8, nz = 7;
    constexpr uint64_t plane = nx * ny;
    constexpr uint64_t cells = plane * nz;
    constexpr uint64_t unknowns = 3 * cells;
    constexpr double dx = 6.25e-9, dy = 6.25e-9, dz = 0.85e-9;
    constexpr double w_sigma = 1.0 / 170.0e-8;
    constexpr double fm_sigma = 1.0 / 168.0e-8;
    constexpr double w_lsf = 2.1e-9;
    constexpr double fm_lsf = 5.0e-9, fm_lj = 1.0e-9, fm_lphi = 1.0e-9;
    constexpr double g_up = 2.5e14, g_down = 2.5e14, g_r = 3.9e14, g_i = 0.0;

    std::vector<uint8_t> h_active(cells, 1u);
    std::vector<double> h_sigma(cells, w_sigma);
    std::vector<double> h_local(9 * cells, 0.0);
    std::vector<double> h_rhs(unknowns, 0.0);
    std::vector<double> h_sol(unknowns, 0.0);
    std::vector<std::array<double, 3>> m_field(cells, {0.0, 0.0, 0.0});

    for (uint64_t z = 0; z < nz; ++z) {
        for (uint64_t y = 0; y < ny; ++y) {
            for (uint64_t x = 0; x < nx; ++x) {
                const uint64_t c = x + nx * (y + ny * z);
                const bool is_fm = z >= 5;
                const double sig = is_fm ? fm_sigma : w_sigma;
                h_sigma[c] = sig;
                const double sf = is_fm
                    ? sig / (2.0 * fm_lsf * fm_lsf)
                    : sig / (2.0 * w_lsf * w_lsf);
                if (!is_fm) {
                    h_local[0 * cells + c] = sf;
                    h_local[4 * cells + c] = sf;
                    h_local[8 * cells + c] = sf;
                    // SHE injection along y-polarized spin at z=4.
                    if (z == 4) h_rhs[1 * cells + c] = 1.0e20;
                } else {
                    const double theta = 0.35 + 0.08 * static_cast<double>(x) +
                                         0.11 * static_cast<double>(y) +
                                         0.2 * static_cast<double>(z - 5);
                    const double phi = 0.25 + 0.13 * (static_cast<double>(x) -
                                                      static_cast<double>(y));
                    const double m[3]{
                        std::sin(theta) * std::cos(phi),
                        std::sin(theta) * std::sin(phi),
                        std::cos(theta)};
                    m_field[c] = {m[0], m[1], m[2]};
                    const double ex = sig / (2.0 * fm_lj * fm_lj);
                    const double dp = sig / (2.0 * fm_lphi * fm_lphi);
                    const double cross[9]{0.0, m[2], -m[1], -m[2], 0.0, m[0], m[1], -m[0], 0.0};
                    for (uint32_t r = 0; r < 3; ++r)
                        for (uint32_t col = 0; col < 3; ++col)
                            h_local[(r * 3 + col) * cells + c] =
                                (r == col ? sf + dp : 0.0) - dp * m[r] * m[col] +
                                ex * cross[r * 3 + col];
                }
            }
        }
    }

    // Build exact z=4 <-> z=5 mixing-conductance CSR interface blocks.
    const uint64_t interface_nonzeros = 4 * plane;
    std::vector<uint64_t> h_row_offsets(cells + 1, 0);
    for (uint64_t xy = 0; xy < plane; ++xy) {
        h_row_offsets[4 * plane + xy + 1] = 2;
        h_row_offsets[5 * plane + xy + 1] = 2;
    }
    for (uint64_t c = 0; c < cells; ++c) h_row_offsets[c + 1] += h_row_offsets[c];
    std::vector<uint32_t> h_cols(interface_nonzeros, 0);
    std::vector<double> h_iblocks(9 * interface_nonzeros, 0.0);
    const double base_gz = 0.5 * (2.0 * w_sigma * fm_sigma / (w_sigma + fm_sigma)) / (dz * dz);
    const double scale = 1.0 / dz;
    const double gl = 0.5 * (g_up + g_down);
    for (uint64_t xy = 0; xy < plane; ++xy) {
        const uint64_t ncell = 4 * plane + xy;
        const uint64_t pcell = 5 * plane + xy;
        const auto &m = m_field[pcell];
        const uint64_t entries[4] = {
            h_row_offsets[ncell], h_row_offsets[ncell] + 1,
            h_row_offsets[pcell], h_row_offsets[pcell] + 1};
        const uint32_t cols[4] = {
            static_cast<uint32_t>(ncell), static_cast<uint32_t>(pcell),
            static_cast<uint32_t>(pcell), static_cast<uint32_t>(ncell)};
        const bool is_self[4] = {true, false, true, false};
        const bool is_from[4] = {true, true, false, false};
        for (uint32_t e = 0; e < 4; ++e) {
            h_cols[entries[e]] = cols[e];
            for (uint32_t r = 0; r < 3; ++r) {
                for (uint32_t col = 0; col < 3; ++col) {
                    const double longitudinal = gl * m[r] * m[col];
                    const double cross =
                        (r == 0 && col == 1) ? m[2] : (r == 0 && col == 2) ? -m[1] :
                        (r == 1 && col == 0) ? -m[2] : (r == 1 && col == 2) ? m[0] :
                        (r == 2 && col == 0) ? m[1] : (r == 2 && col == 1) ? -m[0] : 0.0;
                    const double full = longitudinal +
                        g_r * ((r == col ? 1.0 : 0.0) - m[r] * m[col]) + g_i * cross;
                    const double mat = is_from[e] ? full : longitudinal;
                    const double corr = (is_self[e] ? mat : -mat) * scale +
                        ((r == col) ? (is_self[e] ? -base_gz : base_gz) : 0.0);
                    h_iblocks[(r * 3 + col) * interface_nonzeros + entries[e]] = corr;
                }
            }
        }
    }

    cudaStream_t stream = nullptr;
    require(cudaStreamCreateWithFlags(&stream, cudaStreamNonBlocking) == cudaSuccess,
            "opt4 zline audit: stream create failed");
    uint8_t *d_active = nullptr;
    double *d_sigma = nullptr, *d_local = nullptr, *d_rhs = nullptr, *d_sol = nullptr;
    uint64_t *d_row_offsets = nullptr;
    uint32_t *d_cols = nullptr;
    double *d_iblocks = nullptr;
    auto cleanup = [&]() {
        (void)cudaFree(d_iblocks);
        (void)cudaFree(d_cols);
        (void)cudaFree(d_row_offsets);
        (void)cudaFree(d_sol);
        (void)cudaFree(d_rhs);
        (void)cudaFree(d_local);
        (void)cudaFree(d_sigma);
        (void)cudaFree(d_active);
        (void)cudaStreamDestroy(stream);
    };
    require(cudaMalloc(reinterpret_cast<void **>(&d_active), cells) == cudaSuccess &&
            cudaMalloc(reinterpret_cast<void **>(&d_sigma), cells * sizeof(double)) == cudaSuccess &&
            cudaMalloc(reinterpret_cast<void **>(&d_local), h_local.size() * sizeof(double)) == cudaSuccess &&
            cudaMalloc(reinterpret_cast<void **>(&d_rhs), h_rhs.size() * sizeof(double)) == cudaSuccess &&
            cudaMalloc(reinterpret_cast<void **>(&d_sol), h_sol.size() * sizeof(double)) == cudaSuccess &&
            cudaMalloc(reinterpret_cast<void **>(&d_row_offsets), h_row_offsets.size() * sizeof(uint64_t)) == cudaSuccess &&
            cudaMalloc(reinterpret_cast<void **>(&d_cols), h_cols.size() * sizeof(uint32_t)) == cudaSuccess &&
            cudaMalloc(reinterpret_cast<void **>(&d_iblocks), h_iblocks.size() * sizeof(double)) == cudaSuccess,
            "opt4 zline audit: device alloc failed");
    require(cudaMemcpyAsync(d_active, h_active.data(), cells, cudaMemcpyHostToDevice, stream) == cudaSuccess &&
            cudaMemcpyAsync(d_sigma, h_sigma.data(), cells * sizeof(double), cudaMemcpyHostToDevice, stream) == cudaSuccess &&
            cudaMemcpyAsync(d_local, h_local.data(), h_local.size() * sizeof(double), cudaMemcpyHostToDevice, stream) == cudaSuccess &&
            cudaMemcpyAsync(d_rhs, h_rhs.data(), h_rhs.size() * sizeof(double), cudaMemcpyHostToDevice, stream) == cudaSuccess &&
            cudaMemsetAsync(d_sol, 0, h_sol.size() * sizeof(double), stream) == cudaSuccess &&
            cudaMemcpyAsync(d_row_offsets, h_row_offsets.data(), h_row_offsets.size() * sizeof(uint64_t), cudaMemcpyHostToDevice, stream) == cudaSuccess &&
            cudaMemcpyAsync(d_cols, h_cols.data(), h_cols.size() * sizeof(uint32_t), cudaMemcpyHostToDevice, stream) == cudaSuccess &&
            cudaMemcpyAsync(d_iblocks, h_iblocks.data(), h_iblocks.size() * sizeof(double), cudaMemcpyHostToDevice, stream) == cudaSuccess,
            "opt4 zline audit: host->device upload failed");

    sp::Operator op{};
    op.grid = {{nx, ny, nz}};
    op.cell_size = {{dx, dy, dz}};
    op.active = d_active;
    op.spin_conductivity = d_sigma;
    op.local_block_soa = d_local;
    op.interface_row_offsets = d_row_offsets;
    op.interface_columns = d_cols;
    op.interface_blocks_soa = d_iblocks;
    op.interface_nonzeros = interface_nonzeros;
    op.rhs_soa = d_rhs;
    op.solution_soa = d_sol;
    op.operator_revision = 401;
    op.resolved_device_budget_bytes = UINT64_C(512) * 1024 * 1024;

    sp::HierarchyCache hierarchy{};
    sp::Workspace workspace{};
    sp::BuildMetrics build{};
    require(sp::prepare(op, stream, &hierarchy, &workspace, &build) == 0,
            "opt4 zline audit: sparse::prepare failed");

    sp::PreconditionerAuditMetrics audit{};
    require(sp::audit_preconditioner(op, stream, hierarchy, workspace, &audit) == 0,
            "opt4 zline audit: sparse::audit_preconditioner failed");
    require(audit.additive_relative_error <= 2.0e-12 &&
            audit.homogeneity_relative_error <= 2.0e-12 &&
            audit.repeat_relative_error == 0.0 &&
            std::isfinite(audit.energy) && audit.energy > 0.0,
            "opt4 zline audit: Z-line AMG preconditioner failed linearity/determinism/energy audit");

    sp::SolveMetrics solve{};
    require(sp::solve(op, stream, hierarchy, workspace, 1.0e-10, 100, &solve) == 0 &&
            solve.reason == sp::ConvergenceReason::converged &&
            solve.relative_residual <= 1.0e-10 &&
            solve.iterations <= 12,
            "opt4 zline audit: anisotropic 16x8x7 mixing bilayer did not converge tightly in <= 12 Z-line GMRES iters");
    std::printf("Opt4 Z-line 16x8x7 bilayer audit PASS: iters=%llu res=%.2e add=%.2e hom=%.2e rep=%.2e\n",
                static_cast<unsigned long long>(solve.iterations), solve.relative_residual,
                audit.additive_relative_error, audit.homogeneity_relative_error,
                audit.repeat_relative_error);

    sp::release(&workspace);
    sp::release(&hierarchy);
    cleanup();
}

void verify_opt4_static_assembly_skip_and_invalidation() {
    // 2-material 4x4x7 beta-W/CoFeB bilayer with z=4<->5 mixing interface:
    // verifies static beta-W + static RHS skip matches fresh full assembly
    // across rotated m, invalidates cleanly on charge-voltage update, handles
    // G_up != G_down + polarization != 0, and still rejects non-magnetic NaN.
    int device = -1;
    require(cudaGetDevice(&device) == cudaSuccess, "opt4 static skip: CUDA device required");
    constexpr uint64_t nx = 4, ny = 4, nz = 7;
    constexpr uint64_t plane = nx * ny;
    constexpr uint64_t total_cells = plane * nz;
    constexpr double dx = 6.25e-9, dy = 6.25e-9, dz = 0.85e-9;

    auto run_bilayer_sequence = [&](bool with_interfaces, double g_up, double g_down,
                                    double polarization, double voltage,
                                    bool fresh_second_context, bool inject_beta_w_nan,
                                    bool test_charge_snapshot_switch) {
        const uint64_t mixing_flag =
            with_interfaces ? FULLMAG_FDM_GPU_TRANSPORT_FEATURE_MIXING_V2 : 0;
        const uint64_t create_feats = kChargeSpin | kReadback | mixing_flag;
        const uint64_t desc_feats = kChargeSpin | mixing_flag;
        auto make_ctx = [&]() {
            fullmag_fdm_gpu_transport_context_create_request_v1 req{};
            init_record(req, create_feats);
            req.device_ordinal = device;
            req.precision = FULLMAG_FDM_GPU_TRANSPORT_PRECISION_DOUBLE;
            req.strict_residency = FULLMAG_FDM_GPU_TRANSPORT_BOOL_TRUE;
            req.deterministic = FULLMAG_FDM_GPU_TRANSPORT_BOOL_TRUE;
            req.stream_policy =
                FULLMAG_FDM_GPU_TRANSPORT_STREAM_POLICY_CONTEXT_OWNED_SINGLE_STREAM;
            req.allocator_limit = 128ULL * 1024ULL * 1024ULL;
            req.workspace_limit = 128ULL * 1024ULL * 1024ULL;
            req.requested_device_features = create_feats;
            fullmag_fdm_gpu_transport_context_create_result_v1 res{};
            init_record(res, create_feats);
            require(fullmag_fdm_gpu_transport_context_create_v1(&req, &res) ==
                        FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK,
                    "opt4 static skip: context create failed");
            return res.context_handle;
        };

        auto upload_and_charge = [&](fullmag_fdm_gpu_transport_context_handle_v1 ctx,
                                     double left_voltage, uint64_t rev) {
            std::vector<fullmag_fdm_gpu_transport_spin_cell_v1> cell_recs(total_cells);
            for (uint64_t z = 0; z < nz; ++z) {
                for (uint64_t xy = 0; xy < plane; ++xy) {
                    const uint64_t c = z * plane + xy;
                    auto &r = cell_recs[c];
                    init_record(r, kCharge);
                    r.active = r.conductor = r.spin_active = 1;
                    r.torque_target = z >= 5 ? 1 : 0;
                    r.material_index = z >= 5 ? 2u : 1u;
                    r.region_id = z >= 5 ? 2u : 1u;
                    r.saturation_magnetization = z >= 5 ? 5.21e5 : 0.0;
                }
            }
            fullmag_fdm_gpu_transport_spin_material_v1 mats[2]{};
            init_record(mats[0], kCharge);
            mats[0].material_index = 1;
            mats[0].conductivity = 1.0 / 170.0e-8;
            mats[0].spin_conductivity = 1.0 / 170.0e-8;
            mats[0].polarization = 0.0;
            mats[0].spin_hall_angle = -0.21;
            mats[0].spin_flip_length = 2.1e-9;
            mats[0].exchange_length = 0.0;
            mats[0].dephasing_length = 0.0;
            mats[0].material_revision = rev;
            mats[0].spin_revision = rev;
            init_record(mats[1], kCharge);
            mats[1].material_index = 2;
            mats[1].conductivity = 1.0 / 168.0e-8;
            mats[1].spin_conductivity = 1.0 / 168.0e-8;
            mats[1].polarization = polarization;
            mats[1].spin_hall_angle = 0.0;
            mats[1].spin_flip_length = 5.0e-9;
            mats[1].exchange_length = 1.0e-9;
            mats[1].dephasing_length = 1.0e-9;
            mats[1].material_revision = rev;
            mats[1].spin_revision = rev;

            Scenario sc{};
            sc.nx = nx; sc.ny = ny; sc.nz = nz;
            sc.dx = dx; sc.dy = dy; sc.dz = dz;
            sc.left_voltage = left_voltage;
            sc.right_voltage = 0.0;
            std::vector<fullmag_fdm_gpu_transport_spin_interface_v1> ifaces;
            if (with_interfaces) {
                ifaces.reserve(plane);
                for (uint64_t xy = 0; xy < plane; ++xy) {
                    InterfaceSpec spec{};
                    spec.kind = FULLMAG_FDM_GPU_TRANSPORT_SPIN_INTERFACE_MIXING_CONDUCTANCE_V2;
                    spec.axis = 2;
                    spec.negative_cell = 4 * plane + xy;
                    spec.positive_cell = 5 * plane + xy;
                    spec.from_cell = 4 * plane + xy;
                    spec.to_cell = 5 * plane + xy;
                    spec.g_up = g_up;
                    spec.g_down = g_down;
                    spec.g_r = 3.9e14;
                    spec.g_i = 0.0;
                    spec.magnetization = {0.0, 0.0, 1.0};
                    spec.source_id = 1000 + xy;
                    spec.topology_id = 2000 + xy;
                    ifaces.push_back(gpu_interface(sc, spec));
                }
            }
            std::vector<fullmag_fdm_gpu_transport_charge_face_v1> cfaces;
            std::vector<fullmag_fdm_gpu_transport_spin_boundary_face_v1> sfaces;
            append_external_faces(sc, cfaces, sfaces);
            fullmag_fdm_gpu_transport_formula_ids_v1 formula{};
            init_record(formula, kCharge);
            formula.formula_id = FULLMAG_FDM_GPU_TRANSPORT_CHARGE_FORMULA_OHMIC_FV_V1;
            formula.operator_id = FULLMAG_FDM_GPU_TRANSPORT_CHARGE_OPERATOR_CONSERVATIVE_FV_V1;
            formula.engine_id = FULLMAG_FDM_GPU_TRANSPORT_CHARGE_ENGINE_CG_DEVICE_AMG_V1;
            formula.residual_id = FULLMAG_FDM_GPU_TRANSPORT_CHARGE_RESIDUAL_FIXED_TREE_FP64_V1;
            formula.operator_revision = 23;
            formula.spin_formula_id = FULLMAG_FDM_GPU_TRANSPORT_SPIN_FORMULA_ONE_WAY_FULLMAG_V1;
            formula.spin_operator_id = FULLMAG_FDM_GPU_TRANSPORT_SPIN_OPERATOR_FV_UPWIND_V1;
            formula.electric_reconstruction_id =
                FULLMAG_FDM_GPU_TRANSPORT_ELECTRIC_RECONSTRUCTION_EXACT_FACE_CURRENT_V1;
            formula.interface_formula_id =
                FULLMAG_FDM_GPU_TRANSPORT_INTERFACE_FORMULA_MAGNETOELECTRONIC_FULLMAG_V2;
            formula.torque_operator_id =
                FULLMAG_FDM_GPU_TRANSPORT_TORQUE_OPERATOR_CELL_SURFACE_BALANCE_V1;
            formula.spin_engine_id = FULLMAG_FDM_GPU_TRANSPORT_SPIN_ENGINE_BLOCK_GMRES_CUDA_V1;
            formula.preconditioner_id =
                FULLMAG_FDM_GPU_TRANSPORT_SPIN_PRECONDITIONER_COMPONENT_AMG_BLOCK_JACOBI_V1;
            formula.spin_residual_id = FULLMAG_FDM_GPU_TRANSPORT_SPIN_RESIDUAL_INTEGRATED_L2_V1;
            formula.local_residual_id = FULLMAG_FDM_GPU_TRANSPORT_SPIN_LOCAL_RESIDUAL_FV_V1;
            formula.spin_operator_revision = 29;
            formula.preconditioner_revision = 31;
            formula.gamma_e = 1.76085963023e11;
            formula.gmres_restart = 50;

            std::array<fullmag_fdm_gpu_transport_buffer_view_v1, 6> views{{
                host_view(cell_recs.data(), cell_recs.size(), sizeof(cell_recs[0])),
                host_view(mats, 2, sizeof(mats[0])),
                host_view(ifaces.data(), ifaces.size(),
                          sizeof(fullmag_fdm_gpu_transport_spin_interface_v1)),
                host_view(cfaces.data(), cfaces.size(), sizeof(cfaces[0])),
                host_view(sfaces.data(), sfaces.size(), sizeof(sfaces[0])),
                host_view(&formula, 1, sizeof(formula)),
            }};
            fullmag_fdm_gpu_transport_static_descriptor_v1 desc{};
            init_record(desc, desc_feats);
            desc.grid[0] = nx; desc.grid[1] = ny; desc.grid[2] = nz;
            desc.cell_size[0] = dx; desc.cell_size[1] = dy; desc.cell_size[2] = dz;
            desc.descriptor_revision = rev;
            desc.source_revision = rev;
            std::fill(std::begin(desc.descriptor_digest), std::end(desc.descriptor_digest),
                      static_cast<uint8_t>(0x50 + rev));
            desc.masks_view_ptr = reinterpret_cast<uint64_t>(&views[0]);
            desc.materials_view_ptr = reinterpret_cast<uint64_t>(&views[1]);
            desc.interfaces_view_ptr = reinterpret_cast<uint64_t>(&views[2]);
            desc.charge_faces_view_ptr = reinterpret_cast<uint64_t>(&views[3]);
            desc.spin_faces_view_ptr = reinterpret_cast<uint64_t>(&views[4]);
            desc.formula_ids_view_ptr = reinterpret_cast<uint64_t>(&views[5]);
            require(fullmag_fdm_gpu_transport_static_descriptor_upload_v1(ctx, &desc) ==
                        FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK,
                    "opt4 static skip: descriptor upload failed");
            fullmag_fdm_gpu_charge_solve_request_v1 creq{};
            init_record(creq, kCharge);
            creq.context_handle = ctx;
            creq.solver_policy = FULLMAG_FDM_GPU_TRANSPORT_CHARGE_SOLVER_POLICY_CG_DEVICE_AMG_V1;
            creq.gauge_policy =
                FULLMAG_FDM_GPU_TRANSPORT_GAUGE_POLICY_BOUNDARY_REFERENCE_PER_COMPONENT;
            creq.attempt_id = rev; creq.stage_id = 1;
            creq.source_revision = rev; creq.static_revision = rev;
            creq.relative_tolerance = 1.0e-12; creq.max_iterations = 1000;
            fullmag_fdm_gpu_charge_solve_result_v1 cres{};
            init_record(cres, kCharge);
            require(fullmag_fdm_gpu_transport_solve_charge_v1(&creq, &cres) ==
                        FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK,
                    "opt4 static skip: charge solve failed");
            fullmag_fdm_gpu_charge_snapshot_info_v1 snap{};
            init_record(snap, kCharge);
            require(fullmag_fdm_gpu_transport_accept_charge_snapshot_v1(
                        ctx, cres.provisional_generation, &snap) ==
                        FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK,
                    "opt4 static skip: charge accept failed");
            return snap;
        };

        auto make_m = [&](double angle_offset, bool with_beta_w_nan) {
            std::vector<double> m(3 * total_cells, 0.0);
            for (uint64_t z = 5; z < nz; ++z) {
                for (uint64_t xy = 0; xy < plane; ++xy) {
                    const uint64_t c = z * plane + xy;
                    const double th = 0.4 + angle_offset + 0.05 * static_cast<double>(xy % nx);
                    const double ph = 0.3 - 0.5 * angle_offset + 0.07 * static_cast<double>(xy / nx);
                    m[0 * total_cells + c] = std::sin(th) * std::cos(ph);
                    m[1 * total_cells + c] = std::sin(th) * std::sin(ph);
                    m[2 * total_cells + c] = std::cos(th);
                }
            }
            if (with_beta_w_nan) {
                m[0 * total_cells + 2 * plane + 3] = std::numeric_limits<double>::quiet_NaN();
            }
            return m;
        };

        auto run_spin = [&](fullmag_fdm_gpu_transport_context_handle_v1 ctx,
                            const fullmag_fdm_gpu_charge_snapshot_info_v1 &snap,
                            uint64_t rev, uint64_t stage_id, const std::vector<double> &m_host,
                            uint32_t *out_status, std::vector<double> *out_mu,
                            std::vector<double> *out_torque) {
            double *m_dev = nullptr, *t_dev = nullptr;
            require(cudaMalloc(reinterpret_cast<void **>(&m_dev), m_host.size() * sizeof(double)) == cudaSuccess &&
                    cudaMalloc(reinterpret_cast<void **>(&t_dev), m_host.size() * sizeof(double)) == cudaSuccess,
                    "opt4 static skip: m/torque alloc failed");
            require(cudaMemcpy(m_dev, m_host.data(), m_host.size() * sizeof(double),
                               cudaMemcpyHostToDevice) == cudaSuccess &&
                    cudaMemset(t_dev, 0, m_host.size() * sizeof(double)) == cudaSuccess,
                    "opt4 static skip: m upload failed");
            auto mv = device_view(m_dev, m_host.size(),
                                  FULLMAG_FDM_GPU_TRANSPORT_POINTER_SPACE_DEVICE_READ_ONLY);
            auto tv = device_view(t_dev, m_host.size(),
                                  FULLMAG_FDM_GPU_TRANSPORT_POINTER_SPACE_DEVICE_WRITE_ONLY);
            fullmag_fdm_gpu_steady_spin_solve_request_v1 sreq{};
            init_record(sreq, kChargeSpin);
            sreq.context_handle = ctx;
            sreq.snapshot_handle = snap.snapshot_handle;
            sreq.accepted_sequence = snap.accepted_sequence;
            sreq.m_stage_view_ptr = reinterpret_cast<uint64_t>(&mv);
            sreq.torque_view_ptr = reinterpret_cast<uint64_t>(&tv);
            sreq.solver_policy =
                FULLMAG_FDM_GPU_TRANSPORT_SPIN_SOLVER_POLICY_RESTARTED_GMRES_COMPONENT_AMG_V1;
            sreq.attempt_id = stage_id;
            sreq.stage_id = stage_id;
            sreq.source_revision = rev;
            sreq.operator_revision = 29;
            sreq.relative_tolerance = 1.0e-11;
            sreq.max_iterations = 500;
            fullmag_fdm_gpu_steady_spin_solve_result_v1 sres{};
            init_record(sres, kChargeSpin);
            const uint32_t st = fullmag_fdm_gpu_transport_solve_steady_spin_v1(&sreq, &sres);
            if (out_status != nullptr) *out_status = st;
            if (st == FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK) {
                require(sres.reason == FULLMAG_FDM_GPU_TRANSPORT_CONVERGENCE_CONVERGED,
                        "opt4 static skip: spin solve did not converge");
                if (out_mu != nullptr) {
                    *out_mu = readback(ctx, snap,
                                       FULLMAG_FDM_GPU_TRANSPORT_ARTIFACT_FIELD_MU_S,
                                       3 * total_cells);
                }
                if (out_torque != nullptr) {
                    *out_torque = readback(ctx, snap,
                                           FULLMAG_FDM_GPU_TRANSPORT_ARTIFACT_FIELD_TORQUE_STT,
                                           3 * total_cells);
                }
            }
            (void)cudaFree(t_dev);
            (void)cudaFree(m_dev);
        };

        auto ctx1 = make_ctx();
        auto snap1 = upload_and_charge(ctx1, voltage, 100);
        uint32_t st1 = 0;
        std::vector<double> mu1, tq1;
        run_spin(ctx1, snap1, 100, 1, make_m(0.0, false), &st1, &mu1, &tq1);
        require(st1 == FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK, "opt4 static skip: stage 1 failed");

        // Stage 2: rotated m on SAME context (hits static skip when g_up==g_down && pol==0).
        uint32_t st2 = 0;
        std::vector<double> mu2, tq2;
        run_spin(ctx1, snap1, 100, 2, make_m(0.6, false), &st2, &mu2, &tq2);
        require(st2 == FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK, "opt4 static skip: stage 2 failed");
        double max_mu2 = 0.0;
        for (double v : mu2) max_mu2 = std::max(max_mu2, std::abs(v));
        require(max_mu2 > 1.0e-12, "opt4 static skip: expected nonzero mu_s");

        if (fresh_second_context) {
            auto ctx_ref = make_ctx();
            auto snap_ref = upload_and_charge(ctx_ref, voltage, 100);
            uint32_t st_ref = 0;
            std::vector<double> mu_ref, tq_ref;
            run_spin(ctx_ref, snap_ref, 100, 1, make_m(0.6, false), &st_ref, &mu_ref, &tq_ref);
            require(st_ref == FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK,
                    "opt4 static skip: fresh ref solve failed");
            for (size_t i = 0; i < mu2.size(); ++i) {
                require_close(mu2[i], mu_ref[i], 1.0e-9,
                              "opt4 static skip: mu_s mismatch vs fresh full assembly");
                require_close(tq2[i], tq_ref[i], 1.0e-5,
                              "opt4 static skip: torque mismatch vs fresh full assembly");
            }
            require(fullmag_fdm_gpu_charge_snapshot_destroy_v1(snap_ref.snapshot_handle) ==
                        FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK &&
                    fullmag_fdm_gpu_transport_context_destroy_v1(ctx_ref) ==
                        FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK,
                    "opt4 static skip: ref teardown failed");
        }

        if (inject_beta_w_nan) {
            uint32_t st_nan = 0;
            run_spin(ctx1, snap1, 100, 3, make_m(0.6, true), &st_nan, nullptr, nullptr);
            require(st_nan == FULLMAG_FDM_GPU_TRANSPORT_ERROR_INVALID_DESCRIPTOR,
                    "opt4 static skip: non-magnetic beta-W NaN was not rejected on fast path");
            // Subsequent valid solve must still succeed and match a fresh context.
            uint32_t st_rec = 0;
            std::vector<double> mu_rec, tq_rec;
            run_spin(ctx1, snap1, 100, 4, make_m(0.9, false), &st_rec, &mu_rec, &tq_rec);
            require(st_rec == FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK,
                    "opt4 static skip: post-NaN recovery solve failed");
            auto ctx_ref2 = make_ctx();
            auto snap_ref2 = upload_and_charge(ctx_ref2, voltage, 100);
            uint32_t st_ref2 = 0;
            std::vector<double> mu_ref2, tq_ref2;
            run_spin(ctx_ref2, snap_ref2, 100, 1, make_m(0.9, false), &st_ref2, &mu_ref2, &tq_ref2);
            require(st_ref2 == FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK,
                    "opt4 static skip: post-NaN fresh ref failed");
            for (size_t i = 0; i < mu_rec.size(); ++i) {
                require_close(mu_rec[i], mu_ref2[i], 1.0e-9,
                              "opt4 static skip: post-NaN mu_s mismatch");
                require_close(tq_rec[i], tq_ref2[i], 1.0e-5,
                              "opt4 static skip: post-NaN torque mismatch");
            }
            require(fullmag_fdm_gpu_charge_snapshot_destroy_v1(snap_ref2.snapshot_handle) ==
                        FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK &&
                    fullmag_fdm_gpu_transport_context_destroy_v1(ctx_ref2) ==
                        FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK,
                    "opt4 static skip: ref2 teardown failed");
        }

        if (test_charge_snapshot_switch) {
            fullmag_fdm_gpu_charge_snapshot_info_v1 zero_snap{};
            require(fullmag_fdm_gpu_transport_test_accept_zero_charge_snapshot_v1(
                        ctx1, &zero_snap) == FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK,
                    "opt4 static skip: zero charge snapshot failed");
            uint32_t st_zero = 0;
            std::vector<double> mu_zero, tq_zero;
            run_spin(ctx1, zero_snap, 100, 5, make_m(0.6, false), &st_zero, &mu_zero, &tq_zero);
            require(st_zero == FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK,
                    "opt4 static skip: zero-charge solve failed");
            for (size_t i = 0; i < mu_zero.size(); ++i) {
                require_close(mu_zero[i], 0.0, 1.0e-15,
                              "opt4 static skip: static RHS did not invalidate on zero charge snapshot");
                require_close(tq_zero[i], 0.0, 1.0e-15,
                              "opt4 static skip: torque nonzero on zero charge snapshot");
            }
            // Switching back to snap1 must also invalidate zero RHS and restore mu2/tq2.
            uint32_t st_back = 0;
            std::vector<double> mu_back, tq_back;
            run_spin(ctx1, snap1, 100, 6, make_m(0.6, false), &st_back, &mu_back, &tq_back);
            require(st_back == FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK,
                    "opt4 static skip: switch-back solve failed");
            for (size_t i = 0; i < mu_back.size(); ++i) {
                require_close(mu_back[i], mu2[i], 1.0e-9,
                              "opt4 static skip: switch-back mu_s mismatch");
                require_close(tq_back[i], tq2[i], 1.0e-5,
                              "opt4 static skip: switch-back torque mismatch");
            }
            require(fullmag_fdm_gpu_charge_snapshot_destroy_v1(zero_snap.snapshot_handle) ==
                        FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK,
                    "opt4 static skip: zero_snap destroy failed");
        }
        require(fullmag_fdm_gpu_charge_snapshot_destroy_v1(snap1.snapshot_handle) ==
                    FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK &&
                fullmag_fdm_gpu_transport_context_destroy_v1(ctx1) ==
                    FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK,
                "opt4 static skip: ctx1 destroy failed");
    };

    // Case 1: Static RHS + static beta-W fast path (G_up == G_down, pol == 0)
    // with mixing interfaces, fresh-context parity, and non-magnetic NaN rejection.
    run_bilayer_sequence(true, 2.5e14, 2.5e14, 0.0, 1.0e-3, true, true, false);
    // Case 2: Dynamic RHS path (G_up != G_down, pol != 0) matches fresh full assembly.
    run_bilayer_sequence(true, 3.5e14, 1.5e14, 0.3, 1.0e-3, true, false, false);
    // Case 3: Charge-snapshot invalidation (nonzero -> zero -> nonzero) on same context.
    run_bilayer_sequence(false, 0.0, 0.0, 0.0, 1.0e-3, true, false, true);
    std::puts("Opt4 static beta-W/RHS skip & invalidation contract: PASS");
}

} // namespace

int main() {
    try {
        const auto positive = verify_case(signed_she(1.0e-3));
        const auto negative = verify_case(signed_she(-1.0e-3));
        require(positive.mu.size() == negative.mu.size(), "signed SHE length mismatch");
        for (uint64_t i = 0; i < positive.mu.size(); ++i)
            require_close(positive.mu[i], -negative.mu[i], kAbsolutePotentialTolerance,
                          "integrated direct-SHE sign reversal");
        (void)verify_case(volume_reaction_torque());
        (void)verify_case(unsorted_interfaces());
        verify_opt4_zline_preconditioner_audit();
        verify_opt4_static_assembly_skip_and_invalidation();
        Scenario concurrent_a = signed_she(1.0e-3);
        Scenario concurrent_b = concurrent_a;
        concurrent_a.name = "independent_concurrent_spin_a";
        concurrent_b.name = "independent_concurrent_spin_b";
        require(fullmag_fdm_gpu_transport_test_spin_solve_barrier_v1(2) ==
                    FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK,
                "could not arm independent spin-solve barrier");
        std::exception_ptr concurrent_error;
        std::mutex concurrent_error_mutex;
        auto run_concurrent = [&](const Scenario &scenario) {
            try {
                (void)verify_case(scenario);
            } catch (...) {
                std::lock_guard<std::mutex> lock(concurrent_error_mutex);
                if (!concurrent_error) concurrent_error = std::current_exception();
            }
        };
        std::thread first(run_concurrent, std::cref(concurrent_a));
        std::thread second(run_concurrent, std::cref(concurrent_b));
        first.join();
        second.join();
        (void)fullmag_fdm_gpu_transport_test_spin_solve_barrier_v1(0);
        if (concurrent_error) std::rethrow_exception(concurrent_error);
        std::puts("FDM GPU M1 complete spin-operator CPU parity contract: PASS");
        return EXIT_SUCCESS;
    } catch (const std::exception &error) {
        std::fprintf(stderr, "FAIL: %s\n", error.what());
        return EXIT_FAILURE;
    }
}
