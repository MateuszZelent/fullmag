#include "fullmag_fem_nonlinear_orbit.h"

#include <algorithm>
#include <array>
#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <memory>
#include <vector>

namespace {

constexpr std::size_t kNodeCount = 4;
constexpr std::size_t kFieldLength = 3 * kNodeCount;
constexpr double kEdge = 12.0e-9;
constexpr double pi = 3.14159265358979323846;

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
        std::fprintf(stderr, "%s\n", message);
        std::exit(1);
    }
}

fullmag_fem_plan_desc zeeman_tetrahedron(const std::array<double, kFieldLength> &m) {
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
    plan.material.saturation_magnetisation = 6.0e5;
    plan.material.exchange_stiffness = 1.3e-11;
    plan.material.gyromagnetic_ratio = 2.211e5;
    plan.fe_order = 1;
    plan.hmax = kEdge;
    plan.precision = FULLMAG_FEM_PRECISION_DOUBLE;
    plan.integrator = FULLMAG_FEM_INTEGRATOR_HEUN;
    plan.initial_magnetization_xyz = m.data();
    plan.initial_magnetization_len = m.size();
    plan.dt_seconds = 1e-14;
    plan.gpu_device_index = -1;
    plan.mfem_device_string = "cpu";
    plan.has_external_field = 1;
    plan.external_field_am[2] = 2e5;
    return plan;
}

void solve_finite_cone_on_native_mesh() {
    std::array<double, kFieldLength> reference{};
    for (std::size_t node = 0; node < kNodeCount; ++node) {
        reference[3 * node + 2] = 1.0;
    }
    const auto plan = zeeman_tetrahedron(reference);
    std::unique_ptr<fullmag_fem_backend, decltype(&fullmag_fem_backend_destroy)> backend(
        fullmag_fem_backend_create(&plan), fullmag_fem_backend_destroy);
    check(backend != nullptr, fullmag_fem_backend_last_error(nullptr));

    constexpr uint32_t samples = 32;
    std::vector<double> seed(samples * kFieldLength);
    constexpr double angle = 1.1;
    for (uint32_t p = 0; p < samples; ++p) {
        const double phase = 2 * pi * p / samples;
        for (std::size_t node = 0; node < kNodeCount; ++node) {
            double *m = seed.data() + kFieldLength * p + 3 * node;
            m[0] = std::sin(angle) * std::cos(phase);
            m[1] = std::sin(angle) * std::sin(phase);
            m[2] = std::cos(angle);
        }
    }

    const double expected = plan.material.gyromagnetic_ratio * plan.external_field_am[2];
    fullmag_fem_conservative_orbit_request_v1 request{};
    request.abi_version = FULLMAG_FEM_CONSERVATIVE_ORBIT_ABI_V1;
    request.struct_size = sizeof(request);
    request.harmonics = 2;
    request.seed_phase_count = samples;
    request.reference_m_xyz = reference.data();
    request.reference_len = reference.size();
    request.seed_m_xyz = seed.data();
    request.seed_len = seed.size();
    request.frequency_seed_rad_s = 0.97 * expected;
    request.llg_residual_rtol = 1e-9;
    std::vector<double> out(seed.size(), 0.0);
    fullmag_fem_conservative_orbit_certificate_v1 result{};
    const int status = fullmag_fem_backend_solve_conservative_orbit_v1(
        backend.get(), &request, out.data(), out.size(), &result);
    check(status == FULLMAG_FEM_OK, fullmag_fem_backend_last_error(backend.get()));
    check(std::abs(result.angular_frequency_rad_s / expected - 1) < 1e-9,
          "The computed angular frequency disagrees with Larmor precession");
    check(result.relative_llg_residual <= request.llg_residual_rtol,
          "The certified LLG residual is outside the requested tolerance");
    check(std::equal(out.begin(), out.end(), seed.begin(),
                     [](double a, double b) { return std::abs(a - b) < 1e-8; }),
          "Orbit samples differ from the analytical finite-angle precession");
    std::array<double, kFieldLength> copied{};
    check(fullmag_fem_backend_copy_field_f64(
              backend.get(), FULLMAG_FEM_OBSERVABLE_M, copied.data(), copied.size()) == FULLMAG_FEM_OK,
          "Failed to read the accepted magnetization after orbit computation");
    check(copied == reference, "The orbit solver altered the accepted magnetization");

    auto oversized = request;
    oversized.phase_samples = 1u << 31u;
    check(fullmag_fem_backend_solve_conservative_orbit_v1(
              backend.get(), &oversized, out.data(), out.size(), &result) == FULLMAG_FEM_ERR_INVALID,
          "The derived validation grid must fit the conservative certificate");

    fullmag_fem_stage_transport_callback_v1 torque{};
    torque.abi_version = FULLMAG_FEM_STAGE_TRANSPORT_CALLBACK_ABI_VERSION;
    torque.struct_size = sizeof(torque);
    torque.evaluate = [](void *, const double *, uint64_t, double, uint64_t,
                         double *, uint64_t, uint64_t *, char *, uint64_t) { return 1; };
    check(fullmag_fem_backend_set_stage_transport_callback_v1(backend.get(), &torque) == FULLMAG_FEM_OK,
          fullmag_fem_backend_last_error(backend.get()));
    check(fullmag_fem_backend_solve_conservative_orbit_v1(
              backend.get(), &request, out.data(), out.size(), &result) == FULLMAG_FEM_ERR_UNAVAILABLE,
          "An active transport torque must not be omitted from an accepted conservative orbit");
    check(fullmag_fem_backend_set_stage_transport_callback_v1(backend.get(), nullptr) == FULLMAG_FEM_OK,
          fullmag_fem_backend_last_error(backend.get()));

    const auto accepted_samples = out;
    int polls = 0;
    check(fullmag_fem_backend_set_interrupt_poll(
              backend.get(), [](void *count) { return ++*static_cast<int *>(count) >= 2 ? 1 : 0; },
              &polls) == FULLMAG_FEM_OK, "Failed to register an interrupt callback");
    check(fullmag_fem_backend_solve_conservative_orbit_v1(
              backend.get(), &request, out.data(), out.size(), &result) == FULLMAG_FEM_ERR_INTERRUPTED,
          "An interrupted orbit must use the native cancelled status");
    check(out == accepted_samples, "An interrupted orbit must not write new phase samples");
    check(fullmag_fem_backend_set_interrupt_poll(backend.get(), nullptr, nullptr) == FULLMAG_FEM_OK,
          "Failed to clear the interrupt callback");
    check(fullmag_fem_backend_solve_conservative_orbit_v1(
              backend.get(), &request, out.data(), out.size(), &result) == FULLMAG_FEM_OK,
          fullmag_fem_backend_last_error(backend.get()));
}

} // namespace

int main() {
    solve_finite_cone_on_native_mesh();
    return 0;
}
