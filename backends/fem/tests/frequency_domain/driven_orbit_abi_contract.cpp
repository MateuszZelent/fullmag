#include "fullmag_fem_driven_orbit.h"
#include "fullmag_fem_floquet_hill.h"
#include "forced_bloch_demag_contract.hpp"
#include "backend_handle.hpp"
#include "cpu/frequency_domain/nonlinear/fem_orbit_field.hpp"

#include <algorithm>
#include <array>
#include <cmath>
#include <complex>
#include <cstring>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <limits>
#include <memory>
#include <string>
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

void test_periodic_exchange_weak_form() {
    using Complex = std::complex<double>;
    using Backend = std::unique_ptr<fullmag_fem_backend, decltype(&fullmag_fem_backend_destroy)>;
    std::array<double, kFieldLength> reference{};
    for (std::size_t node = 0; node < kNodeCount; ++node) {
        reference[3u * node + 2u] = 1.0;
    }
    const std::array<uint32_t, 2> seam{1, 2};
    auto plan = rotating_drive_tetrahedron(reference);
    plan.mesh.periodic_node_pairs = seam.data();
    plan.mesh.periodic_node_pairs_len = seam.size();
    plan.has_uniaxial_anisotropy = 0;
    plan.has_external_field = 0;
    std::array<double, 4> a{1e-11, 1e-11, 1.05e-11, 1e-11};
    plan.a_field = a.data();
    plan.a_field_len = a.size();
    Backend invalid(fullmag_fem_backend_create(&plan), fullmag_fem_backend_destroy);
    const char *why = fullmag_fem_backend_last_error(nullptr);
    check(!invalid && why != nullptr && std::strstr(why, "A_field") != nullptr,
          "a 5 percent seam mismatch at 1e-11 J/m must fail during plan creation");
    a[2] = std::nextafter(a[1], 0.0);

    // Independent element integrals on the right tetrahedron, divided
    // through by volume. Check the weak equation directly, without using
    // the assembled MFEM matrices or the production mass solve as oracle.
    const double grad_gram[4][4]{
        {3, -1, -1, -1}, {-1, 1, 0, 0}, {-1, 0, 1, 0}, {-1, 0, 0, 1}};
    const std::size_t spin[4]{0, 1, 1, 2};
    const double phase = 0.41;
    const double base[9]{0, 0, 1, 0, 0, 1, 0, 0, 1};
    const std::array<Complex, 9> variation{{
        {0.4, -0.3}, {0, 1}, {}, {-0.2, 0.6}, {0.7, 0.4}, {}, {1, 0}, {0, 0.5}, {}}};
    for (int consistent : {0, 1}) {
        plan.use_consistent_mass = consistent;
        Backend backend(fullmag_fem_backend_create(&plan), fullmag_fem_backend_destroy);
        check(backend != nullptr, fullmag_fem_backend_last_error(nullptr));
        fullmag::fem::nonlinear::FemOrbitField field(backend->context);
        std::string error;
        const bool prepared = field.prepare_driven(error);
        check(prepared, error.c_str());
        check(field.orbit_nodes() == std::vector<std::size_t>({0, 1, 3}),
              "periodic tetrahedron must keep three independent orbit spins");
        for (const double angle : {0.74, -0.74, 0.0}) {
            const double q[3]{-0.5 * angle / kEdge, 0.5 * angle / kEdge, 0.0};
            const Complex lift[4]{1.0, 1.0, std::polar(1.0, -angle), 1.0};
            std::array<Complex, 9> h{};
            bool ok = field.prepare_periodic_cell_bloch(q, error);
            check(ok, error.c_str());
            ok = field.evaluate_periodic_cell_bloch(
                q, 1, &phase, base, variation.data(), h.data(), error);
            check(ok, error.c_str());
            std::array<Complex, 9> defect{};
            double scale = 0.0;
            for (std::size_t i = 0; i < 4; ++i) {
                for (std::size_t j = 0; j < 4; ++j) {
                    const double mass = consistent ? (i == j ? 0.1 : 0.05) : (i == j ? 0.25 : 0.0);
                    const double stiffness = 2.0 * a[0] * grad_gram[i][j] /
                        (kMu0 * kEdge * kEdge);
                    for (std::size_t c = 0; c < 3; ++c) {
                        const auto index = 3u * spin[j] + c;
                        const Complex lhs = kMs * mass * h[index];
                        const Complex rhs = -stiffness * variation[index];
                        defect[3u * spin[i] + c] += std::conj(lift[i]) * (lhs - rhs) * lift[j];
                        scale = std::max({scale, std::abs(lhs), std::abs(rhs)});
                    }
                }
            }
            check(scale > 0.0 && std::all_of(defect.begin(), defect.end(),
                    [scale](Complex d) { return std::abs(d) < 1e-11 * scale; }),
                  "signed-Q variation must satisfy the exact P1 exchange weak equation");
        }
    }
}

void test_periodic_demag_weak_form(double transverse_bias) {
    using Complex = std::complex<double>;
    using Backend = std::unique_ptr<fullmag_fem_backend, decltype(&fullmag_fem_backend_destroy)>;
    std::array<double, kFieldLength> reference{};
    for (std::size_t node = 0; node < kNodeCount; ++node) {
        reference[3u * node + 2u] = 1.0;
    }
    const std::array<uint32_t, 2> seam{1, 2};
    // One magnetic P1 tetrahedron plus an air tetrahedron sharing the
    // (1,2,3) interface. Clamp phi on the three exterior air faces.
    std::array<double, 15> nodes{};
    std::copy(kNodes.begin(), kNodes.end(), nodes.begin());
    std::fill(nodes.begin() + kFieldLength, nodes.end(), kEdge);
    const std::array<uint32_t, 2> cell_types{FULLMAG_FEM_CELL_TET4, FULLMAG_FEM_CELL_TET4};
    const std::array<uint32_t, 3> cell_offsets{0, 4, 8};
    const std::array<uint32_t, 8> elements{0, 1, 2, 3, 1, 2, 3, 4};
    const std::array<uint64_t, 2> ordinals{0, 1};
    const std::array<uint32_t, 2> materials{1, 0};
    std::array<uint32_t, 6> facet_types{}, roles{};
    facet_types.fill(FULLMAG_FEM_FACET_TRI3);
    roles.fill(FULLMAG_FEM_FACET_ROLE_EXTERIOR);
    const std::array<uint32_t, 7> offsets{0, 3, 6, 9, 12, 15, 18};
    const std::array<uint32_t, 18> faces{
        0, 2, 1, 0, 1, 3, 0, 3, 2, 1, 2, 4, 1, 4, 3, 2, 3, 4};
    const std::array<uint64_t, 6> facet_ordinals{0, 1, 2, 3, 4, 5};
    const std::array<uint32_t, 6> markers{1, 1, 1, 2, 2, 2};
    std::array<double, 15> initial{};
    std::copy(reference.begin(), reference.end(), initial.begin());
    auto plan = rotating_drive_tetrahedron(reference);
    plan.mesh.nodes_xyz = nodes.data();
    plan.mesh.nodes_xyz_len = nodes.size();
    plan.mesh.cell_types = cell_types.data();
    plan.mesh.cell_types_len = cell_types.size();
    plan.mesh.cell_offsets = cell_offsets.data();
    plan.mesh.cell_offsets_len = cell_offsets.size();
    plan.mesh.cell_nodes = elements.data();
    plan.mesh.cell_nodes_len = elements.size();
    plan.mesh.cell_global_ordinals = ordinals.data();
    plan.mesh.cell_global_ordinals_len = ordinals.size();
    plan.mesh.cell_markers = materials.data();
    plan.mesh.cell_markers_len = materials.size();
    plan.mesh.facet_types = facet_types.data();
    plan.mesh.facet_types_len = facet_types.size();
    plan.mesh.facet_roles = roles.data();
    plan.mesh.facet_roles_len = roles.size();
    plan.mesh.facet_offsets = offsets.data();
    plan.mesh.facet_offsets_len = offsets.size();
    plan.mesh.facet_nodes = faces.data();
    plan.mesh.facet_nodes_len = faces.size();
    plan.mesh.facet_global_ordinals = facet_ordinals.data();
    plan.mesh.facet_global_ordinals_len = facet_ordinals.size();
    plan.mesh.facet_markers = markers.data();
    plan.mesh.facet_markers_len = markers.size();
    plan.mesh.periodic_node_pairs = seam.data();
    plan.mesh.periodic_node_pairs_len = seam.size();
    plan.initial_magnetization_xyz = initial.data();
    plan.initial_magnetization_len = initial.size();
    plan.has_uniaxial_anisotropy = 0;
    // A prescribed field has exactly zero field derivative. The exaggerated
    // transverse bias exposes cancellation in full-field differencing at Gamma.
    plan.has_external_field = transverse_bias != 0.0;
    plan.external_field_am[0] = transverse_bias;
    plan.external_field_am[1] = -transverse_bias;
    plan.external_field_am[2] = 0.0;
    plan.use_consistent_mass = 0;
    plan.enable_demag = 1;
    plan.air_box_factor = 1.0;
    plan.demag_realization = FULLMAG_FEM_DEMAG_AIRBOX_DIRICHLET;
    plan.poisson_boundary_marker = 2;
    plan.demag_solver.solver = FULLMAG_FEM_LINEAR_SOLVER_GMRES;
    plan.demag_solver.preconditioner = FULLMAG_FEM_PRECONDITIONER_JACOBI;
    plan.demag_solver.relative_tolerance = 1e-12;
    plan.demag_solver.max_iterations = 100;
    Backend backend(fullmag_fem_backend_create(&plan), fullmag_fem_backend_destroy);
    check(backend != nullptr, fullmag_fem_backend_last_error(nullptr));
    fullmag::fem::nonlinear::FemOrbitField field(backend->context);
    std::string error;
    bool ok = field.prepare_driven(error);
    check(ok, error.c_str());
    check(field.orbit_nodes() == std::vector<std::size_t>({0, 1, 3}),
          "demag test requires the prescribed magnetic trace classes");
    // Potential P2 has four free DOFs, at vertex 0 and the adjacent
    // edge midpoints 01, 02, 03. The other six local DOFs are clamped.
    // In barycentric coordinates the free basis is l0(2l0-1), 4l0*li.
    // Integrate using mean(li*lj)=(1+delta_ij)/20. In units V/L^2 the
    // stiffness matrix is [9 -6 -6 -6; -6 24 4 4; ...]/5.
    const std::array<Complex, 9> variation{{
        {1, -0.5}, {0, 1}, {}, {0.5, 0.25}, {-0.25, 0.5}, {}, {0, 1}, {1, -1}, {}}};
    const double phase = 0.4;
    const double base[9]{0, 0, 1, 0, 0, 1, 0, 0, 1};
    const double gradient[4][3]{{-1, -1, -1}, {1, 0, 0}, {0, 1, 0}, {0, 0, 1}};
    const std::size_t spin[4]{0, 1, 1, 2};
    const double multiplicity[3]{1, 2, 1};
    const double ex = -8.0 * plan.material.exchange_stiffness /
        (kMu0 * kMs * kEdge * kEdge);
    // Mean(l_node * grad(phi_i)) in units 1/L.
    auto coupling = [&](std::size_t i, std::size_t node, std::size_t axis) {
        if (i == 0) return gradient[0][axis] * (node == 0 ? 0.15 : -0.05);
        return (gradient[i][axis] * (node == 0 ? 2 : 1) +
                gradient[0][axis] * (node == i ? 2 : 1)) / 5.0;
    };
    for (double angle : {0.0, 1.0e-6, -0.74, 0.74, 0.0}) {
        const double q[3]{-0.5 * angle / kEdge, 0.5 * angle / kEdge, 0.0};
        const Complex lift[4]{1.0, 1.0, std::polar(1.0, -angle), 1.0};
        const auto &poisson = backend->context.poisson_demag;
        const auto before = poisson.operator_lifecycle.apply_count;
        const auto rhs_before = poisson.rhs_transfer.reuse_count;
        ok = field.prepare_periodic_cell_bloch(q, error);
        check(ok, error.c_str());
        const auto prepared = poisson.operator_lifecycle.apply_count;
        check(prepared - before == (angle == 0.0 ? 9u : 0u),
              "Gamma should need exactly one source solve per Cartesian spin column");
        if (angle != 0.0 && poisson.rhs_transfer.state == "ready") {
            // Nine real loads, plus the three imaginary loads on the seam.
            check(poisson.rhs_transfer.reuse_count - rhs_before == 12u,
                  "only exactly zero imaginary Poisson sources may be skipped");
        }
        check(field.uses_periodic_bloch_demag() == (angle != 0.0),
              "Bloch Poisson certificate must follow the current sector");
        std::array<Complex, 4> charge{}, phi{};
        for (std::size_t node = 0; node < 4; ++node) {
            for (std::size_t axis = 0; axis < 3; ++axis) {
                const auto dm = lift[node] * variation[3 * spin[node] + axis];
                for (std::size_t i = 0; i < 4; ++i) {
                    charge[i] += coupling(i, node, axis) * dm;
                }
            }
        }
        // Closed-form inverse of the four-by-four Dirichlet matrix.
        phi[0] = (8.0 / 9.0) * charge[0] + (charge[1] + charge[2] + charge[3]) / 6.0;
        for (std::size_t i = 1; i < 4; ++i) phi[i] = charge[0] / 6.0 + charge[i] / 4.0;
        std::array<Complex, 9> expected{};
        for (std::size_t node = 0; node < 4; ++node) {
            const Complex pullback = std::conj(lift[node]) / multiplicity[spin[node]];
            for (std::size_t axis = 0; axis < 3; ++axis) {
                Complex h{};
                for (std::size_t i = 0; i < 4; ++i) {
                    h -= 4.0 * kMs * coupling(i, node, axis) * phi[i];
                    double gram = 0.0;
                    for (std::size_t d = 0; d < 3; ++d) gram += gradient[node][d] * gradient[i][d];
                    h += ex * gram * lift[i] * variation[3 * spin[i] + axis];
                }
                expected[3 * spin[node] + axis] += pullback * h;
            }
        }
        for (Complex scale : {Complex(1, 0), Complex(-1e-15, 2e-15), Complex(1e4, -2e4)}) {
            auto direction = variation;
            for (auto &value : direction) value *= scale;
            std::array<Complex, 9> result{};
            ok = field.evaluate_periodic_cell_bloch(
                q, 1u, &phase, base, direction.data(), result.data(), error);
            check(ok, error.c_str());
            double err = 0.0;
            for (std::size_t j = 0u; j < result.size(); ++j) {
                const double defect = std::abs(result[j] / scale - expected[j]) / kMs;
                check(std::isfinite(defect), "Poisson derivative must be finite");
                err = std::max(err, defect);
            }
            std::printf("driven_orbit_abi_contract: Poisson angle=%.8g |scale|=%.8g err/Ms=%.3e\n",
                        angle, std::abs(scale), err);
            check(err < 1e-9, "tangent must match the P2 Poisson and P1 exchange weak solution");
            check(poisson.operator_lifecycle.apply_count == prepared,
                  "a prepared Cartesian operator must not solve again for each tangent");
        }
    }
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
    invalid_request = request;
    invalid_request.phase_samples = 1u << 31u;
    invalid_request.validation_samples = 0u;
    check(fullmag_fem_backend_trace_driven_orbit_v1(
              backend.get(), &invalid_request, accept_certified_point, &invalid_trace, &summary) ==
              FULLMAG_FEM_ERR_INVALID && invalid_trace.next_index == 0u,
          "The derived validation grid must fit the driven certificate");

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

struct CpuCell {
    static constexpr unsigned samples_per_direction = 2;
    static constexpr auto trace = fullmag_fem_backend_trace_driven_orbit_v1;
    static constexpr auto solve = fullmag_fem_backend_solve_periodic_floquet_hill_v1;
    static void configure(fullmag_fem_plan_desc &) {}
};

void test_periodic_demag_branch_spectra() {
    fullmag::fem::test::driven_cell::check_periodic_demag_branch<CpuCell>();
}

} // namespace

int main() {
    test_periodic_exchange_weak_form();
    test_periodic_demag_weak_form(0.0);
    test_periodic_demag_weak_form(5.0e8);
    test_rotating_drive_frc_abi();
    test_periodic_demag_branch_spectra();
    std::puts("PASS: fem_driven_bloch_demag_orbit_abi");
    return 0;
}
