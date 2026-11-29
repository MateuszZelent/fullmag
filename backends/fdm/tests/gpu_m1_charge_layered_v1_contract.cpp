#include "fullmag_fdm.h"
#include "fullmag/fdm/cpu/charge_transport_v1.hpp"

#include <cuda_runtime_api.h>

#include <algorithm>
#include <array>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <fstream>
#include <iomanip>
#include <string>
#include <vector>

namespace {

extern "C" uint32_t fullmag_fdm_gpu_transport_test_charge_perf_audit_v1(
    fullmag_fdm_gpu_transport_context_handle_v1 context,
    uint64_t *last_alloc_count, uint64_t *last_sync_count,
    uint64_t *last_meminfo_count, uint64_t *last_prop_query_count,
    uint64_t *source_update_count, uint64_t *last_cudss_rows,
    uint64_t *last_cudss_nnz, uint32_t *last_thin_film_amg);

template <typename T> void init_record(T &record, uint64_t features = 0) {
    std::memset(&record, 0, sizeof(record));
    record.abi_version = FULLMAG_FDM_GPU_TRANSPORT_ABI_V1;
    record.struct_version = 1;
    record.struct_size = sizeof(record);
    record.required_features = features;
}

fullmag_fdm_gpu_transport_buffer_view_v1 view(
    const void *data, uint64_t count, uint64_t stride, uint32_t element_type,
    uint32_t component_order = FULLMAG_FDM_GPU_TRANSPORT_COMPONENT_ORDER_SCALAR) {
    fullmag_fdm_gpu_transport_buffer_view_v1 result{};
    init_record(result);
    result.address = reinterpret_cast<uint64_t>(data);
    result.element_count = count;
    result.byte_stride = stride;
    result.byte_length = count * stride;
    result.element_type = element_type;
    result.pointer_space = FULLMAG_FDM_GPU_TRANSPORT_POINTER_SPACE_HOST_READ_ONLY;
    result.component_order = component_order;
    return result;
}

void require(bool condition, const char *message) {
    if (!condition) {
        std::fprintf(stderr, "FAIL: %s\n", message);
        std::exit(1);
    }
}

bool close(double actual, double expected, double rtol, double atol = 0.0) {
    return std::abs(actual - expected) <= atol + rtol * std::abs(expected);
}

std::string hex(const uint8_t *bytes, size_t count) {
    std::string value;
    constexpr char digits[] = "0123456789abcdef";
    value.reserve(2 * count);
    for (size_t i = 0; i < count; ++i) {
        value.push_back(digits[bytes[i] >> 4]);
        value.push_back(digits[bytes[i] & 0xf]);
    }
    return value;
}

} // namespace

int main() {
    constexpr uint64_t nx = 64, ny = 4, nz = 2;
    constexpr uint64_t cells = nx * ny * nz;
    constexpr double h = 1.0e-9;
    constexpr double sigma_left = 2.0e6;
    constexpr double sigma_right = 8.0e6;
    constexpr double left_v = 50.0e-3;
    constexpr double right_v = 0.0;
    constexpr double expected_j = 2.5e12;
    constexpr double expected_ra = 2.0e-14;

    int device = -1;
    require(cudaGetDevice(&device) == cudaSuccess, "an actual CUDA device is required; SKIP is forbidden");
    cudaDeviceProp device_properties{};
    require(cudaGetDeviceProperties(&device_properties, device) == cudaSuccess,
            "actual CUDA device properties are required");

    fullmag_fdm_gpu_transport_context_create_request_v1 create{};
    init_record(create, FULLMAG_FDM_GPU_TRANSPORT_FEATURE_M1_CHARGE |
                            FULLMAG_FDM_GPU_TRANSPORT_FEATURE_ARTIFACT_READBACK);
    create.device_ordinal = device;
    create.precision = FULLMAG_FDM_GPU_TRANSPORT_PRECISION_DOUBLE;
    create.strict_residency = FULLMAG_FDM_GPU_TRANSPORT_BOOL_TRUE;
    create.deterministic = FULLMAG_FDM_GPU_TRANSPORT_BOOL_TRUE;
    create.stream_policy = FULLMAG_FDM_GPU_TRANSPORT_STREAM_POLICY_CONTEXT_OWNED_SINGLE_STREAM;
    create.allocator_limit = 128ULL * 1024ULL * 1024ULL;
    create.workspace_limit = 64ULL * 1024ULL * 1024ULL;
    fullmag_fdm_gpu_transport_context_create_result_v1 created{};
    init_record(created);
    require(fullmag_fdm_gpu_transport_context_create_v1(&create, &created) ==
                FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK,
            "typed layered charge context creation failed");

    std::vector<fullmag_fdm_gpu_transport_charge_cell_v1> cell_records(cells);
    for (uint64_t i = 0; i < cells; ++i) {
        init_record(cell_records[i], FULLMAG_FDM_GPU_TRANSPORT_FEATURE_M1_CHARGE);
        cell_records[i].active = 1;
        cell_records[i].conductor = 1;
        cell_records[i].material_index = (i % nx) < 32 ? 0 : 1;
    }
    std::array<fullmag_fdm_gpu_transport_charge_material_v1, 2> materials{};
    for (uint32_t i = 0; i < materials.size(); ++i) {
        init_record(materials[i], FULLMAG_FDM_GPU_TRANSPORT_FEATURE_M1_CHARGE);
        materials[i].material_index = i;
        materials[i].conductivity = i == 0 ? sigma_left : sigma_right;
        materials[i].material_revision = 1;
    }
    std::vector<fullmag_fdm_gpu_transport_charge_face_v1> faces;
    faces.reserve(2 * ny * nz);
    for (uint64_t z = 0; z < nz; ++z) for (uint64_t y = 0; y < ny; ++y) {
        for (int side : {-1, 1}) {
            fullmag_fdm_gpu_transport_charge_face_v1 face{};
            init_record(face, FULLMAG_FDM_GPU_TRANSPORT_FEATURE_M1_CHARGE);
            face.kind = FULLMAG_FDM_GPU_TRANSPORT_CHARGE_BOUNDARY_VOLTAGE;
            face.axis = 0;
            face.side = side;
            face.outward_sign = side;
            face.adjacent_cell = side < 0 ? nx * (y + ny * z)
                                          : nx - 1 + nx * (y + ny * z);
            face.canonical_face_index = side < 0 ? (nx + 1) * (y + ny * z)
                                                 : nx + (nx + 1) * (y + ny * z);
            face.area = h * h;
            face.value = side < 0 ? left_v : right_v;
            face.source_id = 1 + faces.size();
            faces.push_back(face);
        }
    }
    auto add_insulating = [&](uint32_t axis, int side, uint64_t x, uint64_t y, uint64_t z) {
        fullmag_fdm_gpu_transport_charge_face_v1 boundary{};
        init_record(boundary, FULLMAG_FDM_GPU_TRANSPORT_FEATURE_M1_CHARGE);
        boundary.kind = FULLMAG_FDM_GPU_TRANSPORT_CHARGE_BOUNDARY_INSULATING;
        boundary.axis = axis; boundary.side = side; boundary.outward_sign = side;
        boundary.adjacent_cell = x + nx * (y + ny * z);
        boundary.canonical_face_index = axis == 1
            ? x + nx * ((side < 0 ? 0 : ny) + (ny + 1) * z)
            : x + nx * (y + ny * (side < 0 ? 0 : nz));
        boundary.area = h * h; boundary.source_id = 1 + faces.size();
        faces.push_back(boundary);
    };
    for (uint64_t z = 0; z < nz; ++z) for (uint64_t x = 0; x < nx; ++x) {
        add_insulating(1, -1, x, 0, z);
        add_insulating(1, +1, x, ny - 1, z);
    }
    for (uint64_t y = 0; y < ny; ++y) for (uint64_t x = 0; x < nx; ++x) {
        add_insulating(2, -1, x, y, 0);
        add_insulating(2, +1, x, y, nz - 1);
    }
    fullmag_fdm_gpu_transport_charge_formula_ids_v1 formula{};
    init_record(formula, FULLMAG_FDM_GPU_TRANSPORT_FEATURE_M1_CHARGE);
    formula.formula_id = FULLMAG_FDM_GPU_TRANSPORT_CHARGE_FORMULA_OHMIC_FV_V1;
    formula.operator_id = FULLMAG_FDM_GPU_TRANSPORT_CHARGE_OPERATOR_CONSERVATIVE_FV_V1;
    formula.engine_id = FULLMAG_FDM_GPU_TRANSPORT_CHARGE_ENGINE_CG_DEVICE_AMG_V1;
    formula.residual_id = FULLMAG_FDM_GPU_TRANSPORT_CHARGE_RESIDUAL_FIXED_TREE_FP64_V1;
    formula.operator_revision = 1;
    std::array<uint8_t, 1> empty{{0}};
    std::array<fullmag_fdm_gpu_transport_buffer_view_v1, 6> views{{
        view(cell_records.data(), cell_records.size(), sizeof(cell_records[0]),
             FULLMAG_FDM_GPU_TRANSPORT_ELEMENT_TYPE_RAW_BYTES),
        view(materials.data(), materials.size(), sizeof(materials[0]),
             FULLMAG_FDM_GPU_TRANSPORT_ELEMENT_TYPE_RAW_BYTES),
        view(empty.data(), 0, 1, FULLMAG_FDM_GPU_TRANSPORT_ELEMENT_TYPE_RAW_BYTES),
        view(faces.data(), faces.size(), sizeof(faces[0]),
             FULLMAG_FDM_GPU_TRANSPORT_ELEMENT_TYPE_RAW_BYTES),
        view(empty.data(), 0, 1, FULLMAG_FDM_GPU_TRANSPORT_ELEMENT_TYPE_RAW_BYTES),
        view(&formula, 1, sizeof(formula), FULLMAG_FDM_GPU_TRANSPORT_ELEMENT_TYPE_RAW_BYTES),
    }};
    fullmag_fdm_gpu_transport_static_descriptor_v1 descriptor{};
    init_record(descriptor, FULLMAG_FDM_GPU_TRANSPORT_FEATURE_M1_CHARGE);
    descriptor.grid[0] = nx; descriptor.grid[1] = ny; descriptor.grid[2] = nz;
    descriptor.cell_size[0] = descriptor.cell_size[1] = descriptor.cell_size[2] = h;
    descriptor.descriptor_revision = 1;
    descriptor.source_revision = 1;
    std::fill(std::begin(descriptor.descriptor_digest), std::end(descriptor.descriptor_digest), 0x6b);
    descriptor.masks_view_ptr = reinterpret_cast<uint64_t>(&views[0]);
    descriptor.materials_view_ptr = reinterpret_cast<uint64_t>(&views[1]);
    descriptor.interfaces_view_ptr = reinterpret_cast<uint64_t>(&views[2]);
    descriptor.charge_faces_view_ptr = reinterpret_cast<uint64_t>(&views[3]);
    descriptor.spin_faces_view_ptr = reinterpret_cast<uint64_t>(&views[4]);
    descriptor.formula_ids_view_ptr = reinterpret_cast<uint64_t>(&views[5]);
    require(fullmag_fdm_gpu_transport_static_descriptor_upload_v1(created.context_handle, &descriptor) ==
                FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK,
            "typed layered descriptor upload failed");

    fullmag_fdm_gpu_charge_solve_request_v1 solve{};
    init_record(solve, FULLMAG_FDM_GPU_TRANSPORT_FEATURE_M1_CHARGE);
    solve.context_handle = created.context_handle;
    solve.solver_policy = FULLMAG_FDM_GPU_TRANSPORT_CHARGE_SOLVER_POLICY_CG_DEVICE_AMG_V1;
    solve.gauge_policy = FULLMAG_FDM_GPU_TRANSPORT_GAUGE_POLICY_BOUNDARY_REFERENCE_PER_COMPONENT;
    solve.attempt_id = 2; solve.stage_id = 1; solve.source_revision = 1; solve.static_revision = 1;
    solve.relative_tolerance = 1.0e-13; solve.max_iterations = 500;
    fullmag_fdm_gpu_charge_solve_result_v1 solved{};
    init_record(solved, FULLMAG_FDM_GPU_TRANSPORT_FEATURE_M1_CHARGE);
    require(fullmag_fdm_gpu_transport_solve_charge_v1(&solve, &solved) ==
                FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK,
            "typed layered device charge solve failed");
    require(solved.reason == FULLMAG_FDM_GPU_TRANSPORT_CONVERGENCE_CONVERGED,
            "typed layered device charge did not converge");

    fullmag_fdm_gpu_charge_snapshot_info_v1 snapshot{};
    init_record(snapshot, FULLMAG_FDM_GPU_TRANSPORT_FEATURE_M1_CHARGE);
    require(fullmag_fdm_gpu_transport_accept_charge_snapshot_v1(
                created.context_handle, solved.provisional_generation, &snapshot) ==
                FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK,
            "typed layered snapshot accept failed");
    const uint64_t jx_count = (nx + 1) * ny * nz;
    const uint64_t jy_count = nx * (ny + 1) * nz;
    const uint64_t jz_count = nx * ny * (nz + 1);
    std::vector<double> potential(cells);
    std::vector<double> current(jx_count + jy_count + jz_count);
    auto readback = [&](uint32_t field, std::vector<double> &destination) {
        auto destination_view = view(destination.data(), destination.size(), sizeof(double),
                                     FULLMAG_FDM_GPU_TRANSPORT_ELEMENT_TYPE_F64,
                                     field == FULLMAG_FDM_GPU_TRANSPORT_ARTIFACT_FIELD_J_C
                                         ? FULLMAG_FDM_GPU_TRANSPORT_COMPONENT_ORDER_ORIENTED_FACE_XYZ
                                         : FULLMAG_FDM_GPU_TRANSPORT_COMPONENT_ORDER_SCALAR);
        destination_view.pointer_space = FULLMAG_FDM_GPU_TRANSPORT_POINTER_SPACE_HOST_WRITE_ONLY;
        fullmag_fdm_gpu_transport_artifact_request_v1 request{};
        init_record(request, FULLMAG_FDM_GPU_TRANSPORT_FEATURE_M1_CHARGE |
                                 FULLMAG_FDM_GPU_TRANSPORT_FEATURE_ARTIFACT_READBACK);
        request.context_handle = created.context_handle;
        request.snapshot_handle = snapshot.snapshot_handle;
        request.field_id = field;
        request.cadence = FULLMAG_FDM_GPU_TRANSPORT_ARTIFACT_CADENCE_EXPLICIT_REQUEST;
        request.range_count = destination.size();
        request.destination_view_ptr = reinterpret_cast<uint64_t>(&destination_view);
        request.expected_bytes = destination.size() * sizeof(double);
        request.accepted_sequence = snapshot.accepted_sequence;
        require(fullmag_fdm_gpu_transport_readback_artifact_v1(&request) ==
                    FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK,
                "typed layered artifact readback failed");
    };
    readback(FULLMAG_FDM_GPU_TRANSPORT_ARTIFACT_FIELD_V, potential);
    readback(FULLMAG_FDM_GPU_TRANSPORT_ARTIFACT_FIELD_J_C, current);

    fullmag::fdm::cpu::transport::v1::Problem cpu_problem{};
    cpu_problem.grid = {nx, ny, nz, h, h, h};
    cpu_problem.active_cells.assign(cells, 1);
    cpu_problem.conductivity_s_per_m.resize(cells);
    for (uint64_t i = 0; i < cells; ++i)
        cpu_problem.conductivity_s_per_m[i] = (i % nx) < 32 ? sigma_left : sigma_right;
    for (auto &boundary : cpu_problem.boundary.values)
        boundary = fullmag::fdm::cpu::transport::v1::BoundaryCondition::insulating();
    cpu_problem.boundary[fullmag::fdm::cpu::transport::v1::Face::x_min] =
        fullmag::fdm::cpu::transport::v1::BoundaryCondition::voltage(left_v);
    cpu_problem.boundary[fullmag::fdm::cpu::transport::v1::Face::x_max] =
        fullmag::fdm::cpu::transport::v1::BoundaryCondition::voltage(right_v);
    auto cpu = fullmag::fdm::cpu::transport::v1::solve(cpu_problem, {1.0e-13, 1.0e-14, 10000});
    require(cpu.ok(), "independent CPU FP64 layered oracle failed");

    double max_interface_jump = 0.0;
    for (uint64_t z = 0; z < nz; ++z) for (uint64_t y = 0; y < ny; ++y)
        for (uint64_t x = 0; x < nx; ++x) {
            const uint64_t i = x + nx * (y + ny * z);
            const double resistance = x < 32
                ? (static_cast<double>(x) + 0.5) * h / sigma_left
                : 32.0 * h / sigma_left + (static_cast<double>(x) - 31.5) * h / sigma_right;
            const double expected_v = left_v - expected_j * resistance;
            require(close(potential[i], expected_v, 1.0e-10), "layered analytic V mismatch");
            require(close(potential[i], cpu.solution.potential_v[i], 1.0e-10),
                    "layered GPU/CPU potential parity mismatch");
        }
    for (uint64_t i = 0; i < jx_count; ++i) {
        require(close(current[i], expected_j, 1.0e-10), "layered analytic Jx mismatch");
        require(close(current[i], cpu.solution.face_current_density_a_per_m2.x[i], 1.0e-10),
                "layered GPU/CPU Jx parity mismatch");
    }
    for (uint64_t z = 0; z < nz; ++z) for (uint64_t y = 0; y < ny; ++y) {
        const uint64_t interface_face = 32 + (nx + 1) * (y + ny * z);
        max_interface_jump = std::max(max_interface_jump,
            std::abs(current[interface_face] - expected_j) / expected_j);
    }
    require(max_interface_jump <= 1.0e-12, "layered interface flux jump exceeded tolerance");
    require(close(left_v / expected_j, expected_ra, 1.0e-12), "layered RA oracle mismatch");

    const char *direct_env = std::getenv("FULLMAG_FDM_CHARGE_GPU_DIRECT_SOLVER");
    const bool cudss_mode = direct_env != nullptr && std::strcmp(direct_env, "cudss") == 0;
    uint64_t hierarchy_builds = 0, hierarchy_hits = 0, amg_applies = 0;
    uint64_t host_fallback_count = UINT64_MAX, fine_unknowns = 0, coarse_unknowns = 0;
    uint32_t hierarchy_levels = 0;
    std::array<uint8_t, 32> hierarchy_digest{};
    require(fullmag_fdm_gpu_transport_test_charge_audit_v1(
                created.context_handle, &hierarchy_builds, &hierarchy_hits,
                &amg_applies, &host_fallback_count, &fine_unknowns,
                &coarse_unknowns, &hierarchy_levels, hierarchy_digest.data()) ==
                FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK &&
                hierarchy_builds == 1 &&
                (cudss_mode ? amg_applies == 0 : amg_applies == solved.iterations) &&
                host_fallback_count == 0,
            "layered runtime audit did not prove zero fallback");

    require(fullmag_fdm_gpu_charge_snapshot_destroy_v1(snapshot.snapshot_handle) ==
                FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK,
            "layered snapshot destroy failed");
    require(fullmag_fdm_gpu_transport_context_destroy_v1(created.context_handle) ==
                FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK,
            "layered context destroy failed");

    // Thin-film anisotropic AMG (2x2x1 XY semi-coarsening + Z-line Thomas smoother)
    // and cached gx/gy/gz flux reconstruction parity across a finite-G interface.
    {
        constexpr uint64_t tnx = 32, tny = 32, tnz = 6;
        constexpr uint64_t tcells = tnx * tny * tnz;
        constexpr double hx = 4.0e-9, hy = 4.0e-9, hz = 0.5e-9; // 8:1 thin-film aspect ratio
        constexpr double sigma_bot = 2.0e6, sigma_top = 2.0e7;
        constexpr double g_up = 4.0e14, g_down = 4.0e14;
        constexpr double g_total = g_up + g_down;
        constexpr double v_bot = 0.01, v_top = 0.0;
        const double ra_total = 3.0 * hz / sigma_bot + 1.0 / g_total + 3.0 * hz / sigma_top;
        const double expected_jz = (v_bot - v_top) / ra_total;
        const double expected_from_trace = v_bot - expected_jz * (3.0 * hz / sigma_bot);
        const double expected_delta_trace = expected_jz / g_total;
        const double expected_to_trace = expected_from_trace - expected_delta_trace;

        fullmag_fdm_gpu_transport_context_create_request_v1 tcreate = create;
        tcreate.required_features = FULLMAG_FDM_GPU_TRANSPORT_FEATURE_M1_CHARGE |
            FULLMAG_FDM_GPU_TRANSPORT_FEATURE_MIXING_V2 |
            FULLMAG_FDM_GPU_TRANSPORT_FEATURE_ARTIFACT_READBACK;
        fullmag_fdm_gpu_transport_context_create_result_v1 tctx{};
        init_record(tctx);
        require(fullmag_fdm_gpu_transport_context_create_v1(&tcreate, &tctx) ==
                    FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK,
                "thin-film interface context creation failed");

        std::vector<fullmag_fdm_gpu_transport_charge_cell_v1> tcells_vec(tcells);
        for (uint64_t z = 0; z < tnz; ++z) for (uint64_t y = 0; y < tny; ++y)
            for (uint64_t x = 0; x < tnx; ++x) {
                const uint64_t i = x + tnx * (y + tny * z);
                init_record(tcells_vec[i], FULLMAG_FDM_GPU_TRANSPORT_FEATURE_M1_CHARGE);
                tcells_vec[i].active = 1;
                tcells_vec[i].conductor = 1;
                tcells_vec[i].material_index = z < 3 ? 0 : 1;
            }
        std::array<fullmag_fdm_gpu_transport_charge_material_v1, 2> tmats{};
        for (uint32_t m = 0; m < 2; ++m) {
            init_record(tmats[m], FULLMAG_FDM_GPU_TRANSPORT_FEATURE_M1_CHARGE);
            tmats[m].material_index = m;
            tmats[m].conductivity = m == 0 ? sigma_bot : sigma_top;
            tmats[m].material_revision = 1;
        }
        std::vector<fullmag_fdm_gpu_transport_spin_interface_v1> tifaces;
        tifaces.reserve(tnx * tny);
        for (uint64_t y = 0; y < tny; ++y) for (uint64_t x = 0; x < tnx; ++x) {
            fullmag_fdm_gpu_transport_spin_interface_v1 rec{};
            init_record(rec, FULLMAG_FDM_GPU_TRANSPORT_FEATURE_M1_CHARGE |
                                 FULLMAG_FDM_GPU_TRANSPORT_FEATURE_MIXING_V2);
            const uint64_t neg = x + tnx * (y + tny * 2);
            const uint64_t pos = x + tnx * (y + tny * 3);
            rec.kind = FULLMAG_FDM_GPU_TRANSPORT_SPIN_INTERFACE_MIXING_CONDUCTANCE_V2;
            rec.axis = 2;
            rec.orientation = 1;
            rec.negative_cell = neg;
            rec.positive_cell = pos;
            rec.from_cell = neg;
            rec.to_cell = pos;
            rec.canonical_face_index = x + tnx * (y + tny * 3);
            rec.source_id = 1 + tifaces.size();
            rec.topology_id = 10000 + tifaces.size();
            rec.area = hx * hy;
            rec.G_up = g_up;
            rec.G_down = g_down;
            rec.G_r = 1.0e14;
            rec.G_i = 0.0;
            rec.magnetization_xyz[2] = 1.0;
            rec.charge_edge_enabled = 1;
            tifaces.push_back(rec);
        }
        std::vector<fullmag_fdm_gpu_transport_charge_face_v1> tfaces;
        auto push_tface = [&](uint32_t kind, uint32_t axis, int side,
                              uint64_t x, uint64_t y, uint64_t z, double area, double val) {
            fullmag_fdm_gpu_transport_charge_face_v1 f{};
            init_record(f, FULLMAG_FDM_GPU_TRANSPORT_FEATURE_M1_CHARGE);
            f.kind = kind; f.axis = axis; f.side = side; f.outward_sign = side;
            f.adjacent_cell = x + tnx * (y + tny * z);
            f.canonical_face_index = axis == 0
                ? (side < 0 ? 0 : tnx) + (tnx + 1) * (y + tny * z)
                : axis == 1
                    ? x + tnx * ((side < 0 ? 0 : tny) + (tny + 1) * z)
                    : x + tnx * (y + tny * (side < 0 ? 0 : tnz));
            f.area = area; f.value = val; f.source_id = 1 + tfaces.size();
            tfaces.push_back(f);
        };
        for (uint64_t z = 0; z < tnz; ++z) for (uint64_t y = 0; y < tny; ++y) {
            push_tface(FULLMAG_FDM_GPU_TRANSPORT_CHARGE_BOUNDARY_INSULATING, 0, -1, 0, y, z, hy * hz, 0.0);
            push_tface(FULLMAG_FDM_GPU_TRANSPORT_CHARGE_BOUNDARY_INSULATING, 0, +1, tnx - 1, y, z, hy * hz, 0.0);
        }
        for (uint64_t z = 0; z < tnz; ++z) for (uint64_t x = 0; x < tnx; ++x) {
            push_tface(FULLMAG_FDM_GPU_TRANSPORT_CHARGE_BOUNDARY_INSULATING, 1, -1, x, 0, z, hx * hz, 0.0);
            push_tface(FULLMAG_FDM_GPU_TRANSPORT_CHARGE_BOUNDARY_INSULATING, 1, +1, x, tny - 1, z, hx * hz, 0.0);
        }
        for (uint64_t y = 0; y < tny; ++y) for (uint64_t x = 0; x < tnx; ++x) {
            push_tface(FULLMAG_FDM_GPU_TRANSPORT_CHARGE_BOUNDARY_VOLTAGE, 2, -1, x, y, 0, hx * hy, v_bot);
            push_tface(FULLMAG_FDM_GPU_TRANSPORT_CHARGE_BOUNDARY_VOLTAGE, 2, +1, x, y, tnz - 1, hx * hy, v_top);
        }
        std::array<fullmag_fdm_gpu_transport_buffer_view_v1, 6> tviews{{
            view(tcells_vec.data(), tcells_vec.size(), sizeof(tcells_vec[0]),
                 FULLMAG_FDM_GPU_TRANSPORT_ELEMENT_TYPE_RAW_BYTES),
            view(tmats.data(), tmats.size(), sizeof(tmats[0]),
                 FULLMAG_FDM_GPU_TRANSPORT_ELEMENT_TYPE_RAW_BYTES),
            view(tifaces.data(), tifaces.size(), sizeof(tifaces[0]),
                 FULLMAG_FDM_GPU_TRANSPORT_ELEMENT_TYPE_RAW_BYTES),
            view(tfaces.data(), tfaces.size(), sizeof(tfaces[0]),
                 FULLMAG_FDM_GPU_TRANSPORT_ELEMENT_TYPE_RAW_BYTES),
            view(empty.data(), 0, 1, FULLMAG_FDM_GPU_TRANSPORT_ELEMENT_TYPE_RAW_BYTES),
            view(&formula, 1, sizeof(formula), FULLMAG_FDM_GPU_TRANSPORT_ELEMENT_TYPE_RAW_BYTES),
        }};
        fullmag_fdm_gpu_transport_static_descriptor_v1 tdesc{};
        init_record(tdesc, FULLMAG_FDM_GPU_TRANSPORT_FEATURE_M1_CHARGE);
        tdesc.grid[0] = tnx; tdesc.grid[1] = tny; tdesc.grid[2] = tnz;
        tdesc.cell_size[0] = hx; tdesc.cell_size[1] = hy; tdesc.cell_size[2] = hz;
        tdesc.descriptor_revision = tdesc.source_revision = 1;
        std::fill(std::begin(tdesc.descriptor_digest), std::end(tdesc.descriptor_digest), 0x4c);
        tdesc.masks_view_ptr = reinterpret_cast<uint64_t>(&tviews[0]);
        tdesc.materials_view_ptr = reinterpret_cast<uint64_t>(&tviews[1]);
        tdesc.interfaces_view_ptr = reinterpret_cast<uint64_t>(&tviews[2]);
        tdesc.charge_faces_view_ptr = reinterpret_cast<uint64_t>(&tviews[3]);
        tdesc.spin_faces_view_ptr = reinterpret_cast<uint64_t>(&tviews[4]);
        tdesc.formula_ids_view_ptr = reinterpret_cast<uint64_t>(&tviews[5]);
        require(fullmag_fdm_gpu_transport_static_descriptor_upload_v1(
                    tctx.context_handle, &tdesc) == FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK,
                "thin-film interface descriptor upload failed");

        auto treq = solve;
        treq.context_handle = tctx.context_handle;
        treq.attempt_id = 1;
        fullmag_fdm_gpu_charge_solve_result_v1 tres{};
        init_record(tres, FULLMAG_FDM_GPU_TRANSPORT_FEATURE_M1_CHARGE);
        require(fullmag_fdm_gpu_transport_solve_charge_v1(&treq, &tres) ==
                    FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK &&
                    tres.reason == FULLMAG_FDM_GPU_TRANSPORT_CONVERGENCE_CONVERGED &&
                    tres.physical_residual <= 1.0e-10 &&
                    tres.component_balance <= 1.0e-10 &&
                    tres.electrode_balance <= 1.0e-10,
                "thin-film interface charge solve did not converge");
        uint32_t thin_film_used = 0;
        require(fullmag_fdm_gpu_transport_test_charge_perf_audit_v1(
                    tctx.context_handle, nullptr, nullptr, nullptr, nullptr,
                    nullptr, nullptr, nullptr, &thin_film_used) ==
                    FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK,
                "thin-film perf audit failed");
        if (!cudss_mode) {
            require(thin_film_used == 1 && tres.iterations <= 32,
                    "thin-film anisotropic AMG did not activate or converged slowly");
        }
        fullmag_fdm_gpu_charge_snapshot_info_v1 tsnap{};
        init_record(tsnap, FULLMAG_FDM_GPU_TRANSPORT_FEATURE_M1_CHARGE);
        require(fullmag_fdm_gpu_transport_accept_charge_snapshot_v1(
                    tctx.context_handle, tres.provisional_generation, &tsnap) ==
                    FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK,
                "thin-film interface snapshot accept failed");

        const uint64_t tjx = (tnx + 1) * tny * tnz;
        const uint64_t tjy = tnx * (tny + 1) * tnz;
        const uint64_t tjz = tnx * tny * (tnz + 1);
        std::vector<double> tv(tcells), tj(tjx + tjy + tjz);
        auto tread = [&](uint32_t field, std::vector<double> &dst) {
            auto dv = view(dst.data(), dst.size(), sizeof(double),
                           FULLMAG_FDM_GPU_TRANSPORT_ELEMENT_TYPE_F64,
                           field == FULLMAG_FDM_GPU_TRANSPORT_ARTIFACT_FIELD_J_C
                               ? FULLMAG_FDM_GPU_TRANSPORT_COMPONENT_ORDER_ORIENTED_FACE_XYZ
                               : FULLMAG_FDM_GPU_TRANSPORT_COMPONENT_ORDER_SCALAR);
            dv.pointer_space = FULLMAG_FDM_GPU_TRANSPORT_POINTER_SPACE_HOST_WRITE_ONLY;
            fullmag_fdm_gpu_transport_artifact_request_v1 req{};
            init_record(req, FULLMAG_FDM_GPU_TRANSPORT_FEATURE_M1_CHARGE |
                                 FULLMAG_FDM_GPU_TRANSPORT_FEATURE_ARTIFACT_READBACK);
            req.context_handle = tctx.context_handle;
            req.snapshot_handle = tsnap.snapshot_handle;
            req.field_id = field;
            req.cadence = FULLMAG_FDM_GPU_TRANSPORT_ARTIFACT_CADENCE_EXPLICIT_REQUEST;
            req.range_count = dst.size();
            req.destination_view_ptr = reinterpret_cast<uint64_t>(&dv);
            req.expected_bytes = dst.size() * sizeof(double);
            req.accepted_sequence = tsnap.accepted_sequence;
            require(fullmag_fdm_gpu_transport_readback_artifact_v1(&req) ==
                        FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK,
                    "thin-film artifact readback failed");
        };
        tread(FULLMAG_FDM_GPU_TRANSPORT_ARTIFACT_FIELD_V, tv);
        tread(FULLMAG_FDM_GPU_TRANSPORT_ARTIFACT_FIELD_J_C, tj);
        for (uint64_t z = 0; z < tnz; ++z) {
            const double expected_v = z < 3
                ? v_bot - expected_jz * (static_cast<double>(z) + 0.5) * hz / sigma_bot
                : v_bot - expected_jz * (3.0 * hz / sigma_bot + 1.0 / g_total +
                                         (static_cast<double>(z) - 2.5) * hz / sigma_top);
            for (uint64_t y = 0; y < tny; ++y) for (uint64_t x = 0; x < tnx; ++x) {
                const uint64_t i = x + tnx * (y + tny * z);
                require(close(tv[i], expected_v, 1.0e-10),
                        "thin-film finite-G interface V mismatch");
            }
        }
        for (uint64_t i = 0; i < tjx + tjy; ++i)
            require(std::abs(tj[i]) <= 1.0e-10 * expected_jz,
                    "thin-film transverse flux non-zero");
        for (uint64_t i = 0; i < tjz; ++i)
            require(close(tj[tjx + tjy + i], expected_jz, 1.0e-10),
                    "thin-film cached-gz Jz mismatch across finite-G interface");

        std::vector<fullmag_fdm_gpu_transport_charge_interface_trace_v1> traces(tifaces.size());
        {
            auto tv_view = view(traces.data(), traces.size(), sizeof(traces[0]),
                                FULLMAG_FDM_GPU_TRANSPORT_ELEMENT_TYPE_RAW_BYTES);
            tv_view.pointer_space = FULLMAG_FDM_GPU_TRANSPORT_POINTER_SPACE_HOST_WRITE_ONLY;
            fullmag_fdm_gpu_transport_artifact_request_v1 req{};
            init_record(req, FULLMAG_FDM_GPU_TRANSPORT_FEATURE_M1_CHARGE |
                                 FULLMAG_FDM_GPU_TRANSPORT_FEATURE_ARTIFACT_READBACK);
            req.context_handle = tctx.context_handle;
            req.snapshot_handle = tsnap.snapshot_handle;
            req.field_id = FULLMAG_FDM_GPU_TRANSPORT_ARTIFACT_FIELD_CHARGE_INTERFACE_TRACE;
            req.cadence = FULLMAG_FDM_GPU_TRANSPORT_ARTIFACT_CADENCE_EXPLICIT_REQUEST;
            req.range_count = traces.size();
            req.destination_view_ptr = reinterpret_cast<uint64_t>(&tv_view);
            req.expected_bytes = traces.size() * sizeof(traces[0]);
            req.accepted_sequence = tsnap.accepted_sequence;
            require(fullmag_fdm_gpu_transport_readback_artifact_v1(&req) ==
                        FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK,
                    "thin-film interface trace readback failed");
            for (const auto &tr : traces) {
                require(close(tr.from_trace_v, expected_from_trace, 1.0e-10) &&
                            close(tr.to_trace_v, expected_to_trace, 1.0e-10) &&
                            close(tr.delta_trace_v, expected_delta_trace, 1.0e-10) &&
                            close(tr.oriented_current_density, expected_jz, 1.0e-10),
                        "thin-film cached-gz interface trace parity mismatch");
            }
        }
        require(fullmag_fdm_gpu_charge_snapshot_destroy_v1(tsnap.snapshot_handle) ==
                    FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK,
                "thin-film snapshot destroy failed");
        treq.attempt_id = 2;
        fullmag_fdm_gpu_charge_solve_result_v1 tres2{};
        init_record(tres2, FULLMAG_FDM_GPU_TRANSPORT_FEATURE_M1_CHARGE);
        require(fullmag_fdm_gpu_transport_solve_charge_v1(&treq, &tres2) ==
                    FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK &&
                    tres2.reason == FULLMAG_FDM_GPU_TRANSPORT_CONVERGENCE_CONVERGED &&
                    tres2.iterations == 0,
                "thin-film warm solve did not converge in 0 iterations");
        uint64_t allocs = UINT64_MAX, syncs = UINT64_MAX, meminfos = UINT64_MAX, prop_q = UINT64_MAX;
        require(fullmag_fdm_gpu_transport_test_charge_perf_audit_v1(
                    tctx.context_handle, &allocs, &syncs, &meminfos, &prop_q,
                    nullptr, nullptr, nullptr, nullptr) ==
                    FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK &&
                    allocs == 0 && meminfos == 0 && prop_q == 0 &&
                    (cudss_mode ? syncs <= 2 : syncs == 1),
                "thin-film warm solve incurred alloc/driver/sync churn");
        require(fullmag_fdm_gpu_transport_context_destroy_v1(tctx.context_handle) ==
                    FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK,
                "thin-film interface context destroy failed");
    }

    // Lateral-voltage thin-film bilayer (8:1 aspect ratio, 10x Z conductivity jump)
    // verified against the independent CPU FP64 charge oracle.
    {
        constexpr uint64_t lnx = 32, lny = 16, lnz = 4;
        constexpr uint64_t lcells = lnx * lny * lnz;
        constexpr double hx = 4.0e-9, hy = 4.0e-9, hz = 0.5e-9;
        constexpr double sigma_bot = 2.0e6, sigma_top = 2.0e7;
        constexpr double lv_left = 0.01, lv_right = 0.0;

        fullmag_fdm_gpu_transport_context_create_result_v1 lctx{};
        init_record(lctx);
        require(fullmag_fdm_gpu_transport_context_create_v1(&create, &lctx) ==
                    FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK,
                "lateral thin-film context creation failed");
        std::vector<fullmag_fdm_gpu_transport_charge_cell_v1> lcells_vec(lcells);
        for (uint64_t z = 0; z < lnz; ++z) for (uint64_t y = 0; y < lny; ++y)
            for (uint64_t x = 0; x < lnx; ++x) {
                const uint64_t i = x + lnx * (y + lny * z);
                init_record(lcells_vec[i], FULLMAG_FDM_GPU_TRANSPORT_FEATURE_M1_CHARGE);
                lcells_vec[i].active = 1;
                lcells_vec[i].conductor = 1;
                lcells_vec[i].material_index = z < 2 ? 0 : 1;
            }
        std::array<fullmag_fdm_gpu_transport_charge_material_v1, 2> lmats{};
        for (uint32_t m = 0; m < 2; ++m) {
            init_record(lmats[m], FULLMAG_FDM_GPU_TRANSPORT_FEATURE_M1_CHARGE);
            lmats[m].material_index = m;
            lmats[m].conductivity = m == 0 ? sigma_bot : sigma_top;
            lmats[m].material_revision = 1;
        }
        std::vector<fullmag_fdm_gpu_transport_charge_face_v1> lfaces;
        auto push_lface = [&](uint32_t kind, uint32_t axis, int side,
                              uint64_t x, uint64_t y, uint64_t z, double area, double val) {
            fullmag_fdm_gpu_transport_charge_face_v1 f{};
            init_record(f, FULLMAG_FDM_GPU_TRANSPORT_FEATURE_M1_CHARGE);
            f.kind = kind; f.axis = axis; f.side = side; f.outward_sign = side;
            f.adjacent_cell = x + lnx * (y + lny * z);
            f.canonical_face_index = axis == 0
                ? (side < 0 ? 0 : lnx) + (lnx + 1) * (y + lny * z)
                : axis == 1
                    ? x + lnx * ((side < 0 ? 0 : lny) + (lny + 1) * z)
                    : x + lnx * (y + lny * (side < 0 ? 0 : lnz));
            f.area = area; f.value = val; f.source_id = 1 + lfaces.size();
            lfaces.push_back(f);
        };
        for (uint64_t z = 0; z < lnz; ++z) for (uint64_t y = 0; y < lny; ++y) {
            push_lface(FULLMAG_FDM_GPU_TRANSPORT_CHARGE_BOUNDARY_VOLTAGE, 0, -1, 0, y, z, hy * hz, lv_left);
            push_lface(FULLMAG_FDM_GPU_TRANSPORT_CHARGE_BOUNDARY_VOLTAGE, 0, +1, lnx - 1, y, z, hy * hz, lv_right);
        }
        for (uint64_t z = 0; z < lnz; ++z) for (uint64_t x = 0; x < lnx; ++x) {
            push_lface(FULLMAG_FDM_GPU_TRANSPORT_CHARGE_BOUNDARY_INSULATING, 1, -1, x, 0, z, hx * hz, 0.0);
            push_lface(FULLMAG_FDM_GPU_TRANSPORT_CHARGE_BOUNDARY_INSULATING, 1, +1, x, lny - 1, z, hx * hz, 0.0);
        }
        for (uint64_t y = 0; y < lny; ++y) for (uint64_t x = 0; x < lnx; ++x) {
            push_lface(FULLMAG_FDM_GPU_TRANSPORT_CHARGE_BOUNDARY_INSULATING, 2, -1, x, y, 0, hx * hy, 0.0);
            push_lface(FULLMAG_FDM_GPU_TRANSPORT_CHARGE_BOUNDARY_INSULATING, 2, +1, x, y, lnz - 1, hx * hy, 0.0);
        }
        std::array<fullmag_fdm_gpu_transport_buffer_view_v1, 6> lviews{{
            view(lcells_vec.data(), lcells_vec.size(), sizeof(lcells_vec[0]),
                 FULLMAG_FDM_GPU_TRANSPORT_ELEMENT_TYPE_RAW_BYTES),
            view(lmats.data(), lmats.size(), sizeof(lmats[0]),
                 FULLMAG_FDM_GPU_TRANSPORT_ELEMENT_TYPE_RAW_BYTES),
            view(empty.data(), 0, 1, FULLMAG_FDM_GPU_TRANSPORT_ELEMENT_TYPE_RAW_BYTES),
            view(lfaces.data(), lfaces.size(), sizeof(lfaces[0]),
                 FULLMAG_FDM_GPU_TRANSPORT_ELEMENT_TYPE_RAW_BYTES),
            view(empty.data(), 0, 1, FULLMAG_FDM_GPU_TRANSPORT_ELEMENT_TYPE_RAW_BYTES),
            view(&formula, 1, sizeof(formula), FULLMAG_FDM_GPU_TRANSPORT_ELEMENT_TYPE_RAW_BYTES),
        }};
        fullmag_fdm_gpu_transport_static_descriptor_v1 ldesc{};
        init_record(ldesc, FULLMAG_FDM_GPU_TRANSPORT_FEATURE_M1_CHARGE);
        ldesc.grid[0] = lnx; ldesc.grid[1] = lny; ldesc.grid[2] = lnz;
        ldesc.cell_size[0] = hx; ldesc.cell_size[1] = hy; ldesc.cell_size[2] = hz;
        ldesc.descriptor_revision = ldesc.source_revision = 1;
        std::fill(std::begin(ldesc.descriptor_digest), std::end(ldesc.descriptor_digest), 0x5d);
        ldesc.masks_view_ptr = reinterpret_cast<uint64_t>(&lviews[0]);
        ldesc.materials_view_ptr = reinterpret_cast<uint64_t>(&lviews[1]);
        ldesc.interfaces_view_ptr = reinterpret_cast<uint64_t>(&lviews[2]);
        ldesc.charge_faces_view_ptr = reinterpret_cast<uint64_t>(&lviews[3]);
        ldesc.spin_faces_view_ptr = reinterpret_cast<uint64_t>(&lviews[4]);
        ldesc.formula_ids_view_ptr = reinterpret_cast<uint64_t>(&lviews[5]);
        require(fullmag_fdm_gpu_transport_static_descriptor_upload_v1(
                    lctx.context_handle, &ldesc) == FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK,
                "lateral thin-film descriptor upload failed");

        auto lreq = solve;
        lreq.context_handle = lctx.context_handle;
        lreq.attempt_id = 1;
        fullmag_fdm_gpu_charge_solve_result_v1 lres{};
        init_record(lres, FULLMAG_FDM_GPU_TRANSPORT_FEATURE_M1_CHARGE);
        require(fullmag_fdm_gpu_transport_solve_charge_v1(&lreq, &lres) ==
                    FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK &&
                    lres.reason == FULLMAG_FDM_GPU_TRANSPORT_CONVERGENCE_CONVERGED &&
                    lres.physical_residual <= 1.0e-10 &&
                    lres.component_balance <= 1.0e-10 &&
                    lres.electrode_balance <= 1.0e-10,
                "lateral thin-film charge solve did not converge");
        uint32_t lateral_thin_film = 0;
        require(fullmag_fdm_gpu_transport_test_charge_perf_audit_v1(
                    lctx.context_handle, nullptr, nullptr, nullptr, nullptr,
                    nullptr, nullptr, nullptr, &lateral_thin_film) ==
                    FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK,
                "lateral thin-film perf audit failed");
        if (!cudss_mode) {
            require(lateral_thin_film == 1 && lres.iterations <= 40,
                    "lateral thin-film anisotropic AMG did not activate or converged slowly");
        }
        fullmag_fdm_gpu_charge_snapshot_info_v1 lsnap{};
        init_record(lsnap, FULLMAG_FDM_GPU_TRANSPORT_FEATURE_M1_CHARGE);
        require(fullmag_fdm_gpu_transport_accept_charge_snapshot_v1(
                    lctx.context_handle, lres.provisional_generation, &lsnap) ==
                    FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK,
                "lateral thin-film snapshot accept failed");

        const uint64_t ljx = (lnx + 1) * lny * lnz;
        const uint64_t ljy = lnx * (lny + 1) * lnz;
        const uint64_t ljz = lnx * lny * (lnz + 1);
        std::vector<double> lv(lcells), lj(ljx + ljy + ljz);
        auto lread = [&](uint32_t field, std::vector<double> &dst) {
            auto dv = view(dst.data(), dst.size(), sizeof(double),
                           FULLMAG_FDM_GPU_TRANSPORT_ELEMENT_TYPE_F64,
                           field == FULLMAG_FDM_GPU_TRANSPORT_ARTIFACT_FIELD_J_C
                               ? FULLMAG_FDM_GPU_TRANSPORT_COMPONENT_ORDER_ORIENTED_FACE_XYZ
                               : FULLMAG_FDM_GPU_TRANSPORT_COMPONENT_ORDER_SCALAR);
            dv.pointer_space = FULLMAG_FDM_GPU_TRANSPORT_POINTER_SPACE_HOST_WRITE_ONLY;
            fullmag_fdm_gpu_transport_artifact_request_v1 req{};
            init_record(req, FULLMAG_FDM_GPU_TRANSPORT_FEATURE_M1_CHARGE |
                                 FULLMAG_FDM_GPU_TRANSPORT_FEATURE_ARTIFACT_READBACK);
            req.context_handle = lctx.context_handle;
            req.snapshot_handle = lsnap.snapshot_handle;
            req.field_id = field;
            req.cadence = FULLMAG_FDM_GPU_TRANSPORT_ARTIFACT_CADENCE_EXPLICIT_REQUEST;
            req.range_count = dst.size();
            req.destination_view_ptr = reinterpret_cast<uint64_t>(&dv);
            req.expected_bytes = dst.size() * sizeof(double);
            req.accepted_sequence = lsnap.accepted_sequence;
            require(fullmag_fdm_gpu_transport_readback_artifact_v1(&req) ==
                        FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK,
                    "lateral thin-film artifact readback failed");
        };
        lread(FULLMAG_FDM_GPU_TRANSPORT_ARTIFACT_FIELD_V, lv);
        lread(FULLMAG_FDM_GPU_TRANSPORT_ARTIFACT_FIELD_J_C, lj);

        fullmag::fdm::cpu::transport::v1::Problem lcpu{};
        lcpu.grid = {lnx, lny, lnz, hx, hy, hz};
        lcpu.active_cells.assign(lcells, 1);
        lcpu.conductivity_s_per_m.resize(lcells);
        for (uint64_t z = 0; z < lnz; ++z) for (uint64_t y = 0; y < lny; ++y)
            for (uint64_t x = 0; x < lnx; ++x)
                lcpu.conductivity_s_per_m[x + lnx * (y + lny * z)] = z < 2 ? sigma_bot : sigma_top;
        for (auto &b : lcpu.boundary.values)
            b = fullmag::fdm::cpu::transport::v1::BoundaryCondition::insulating();
        lcpu.boundary[fullmag::fdm::cpu::transport::v1::Face::x_min] =
            fullmag::fdm::cpu::transport::v1::BoundaryCondition::voltage(lv_left);
        lcpu.boundary[fullmag::fdm::cpu::transport::v1::Face::x_max] =
            fullmag::fdm::cpu::transport::v1::BoundaryCondition::voltage(lv_right);
        auto cpu_res = fullmag::fdm::cpu::transport::v1::solve(lcpu, {1.0e-13, 1.0e-14, 10000});
        require(cpu_res.ok(), "lateral thin-film CPU FP64 oracle failed");
        for (uint64_t i = 0; i < lcells; ++i)
            require(close(lv[i], cpu_res.solution.potential_v[i], 1.0e-10, 1.0e-14),
                    "lateral thin-film GPU/CPU potential parity mismatch");
        for (uint64_t i = 0; i < ljx; ++i)
            require(close(lj[i], cpu_res.solution.face_current_density_a_per_m2.x[i], 1.0e-10, 1.0e-6),
                    "lateral thin-film GPU/CPU Jx parity mismatch");
        require(fullmag_fdm_gpu_charge_snapshot_destroy_v1(lsnap.snapshot_handle) ==
                    FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK &&
                    fullmag_fdm_gpu_transport_context_destroy_v1(lctx.context_handle) ==
                    FULLMAG_FDM_GPU_TRANSPORT_ERROR_OK,
                "lateral thin-film cleanup failed");
    }
    const char *evidence_path = std::getenv("FULLMAG_FDM_GPU_M1_CHARGE_LAYERED_EVIDENCE_PATH");
    require(evidence_path != nullptr && evidence_path[0] != '\0', "layered evidence path is required");
    std::ofstream evidence(evidence_path, std::ios::trunc);
    evidence << "{\n  \"workload\": \"charge_layered_v1\",\n"
             << "  \"device_ordinal\": " << device << ",\n"
             << "  \"device_name\": \"" << device_properties.name << "\",\n"
             << "  \"device_uuid\": \"" << hex(created.device_uuid, 16) << "\",\n"
             << "  \"compute_major\": " << created.compute_major << ",\n"
             << "  \"compute_minor\": " << created.compute_minor << ",\n"
             << "  \"cuda_runtime\": " << created.cuda_runtime << ",\n"
             << "  \"cuda_driver\": " << created.cuda_driver << ",\n"
             << "  \"build_digest\": \"" << hex(created.build_digest, 32) << "\",\n"
             << "  \"engine_id\": \"fdm_charge_cg_cuda_v1\",\n"
             << "  \"operator_id\": \"fv_charge_harmonic_v1\",\n"
             << "  \"residual_id\": \"fixed_tree_fp64_v1\",\n"
             << "  \"iterations\": " << solved.iterations << ",\n"
             << std::setprecision(17)
             << "  \"algebraic_residual\": " << solved.algebraic_residual << ",\n"
             << "  \"physical_residual\": " << solved.physical_residual << ",\n"
             << "  \"interface_flux_jump\": " << max_interface_jump << ",\n"
             << "  \"snapshot_digest\": \"" << hex(snapshot.snapshot_content_digest, 32) << "\",\n"
             << "  \"host_fallback_count\": " << host_fallback_count << "\n}\n";
    require(evidence.good(), "failed to commit layered evidence JSON");
    return 0;
}
