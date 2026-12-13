#include "fullmag_fem_autonomous_orbit.h"
#include "fullmag_fem_floquet_hill.h"
#include "backend_handle.hpp"
#include "context.hpp"
#include "cpu/frequency_domain/nonlinear/fem_orbit_field.hpp"

#include <algorithm>
#include <array>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <memory>
#include <limits>
#include <string>
#include <vector>

static_assert(sizeof(fullmag_fem_autonomous_orbit_request_v1) == 208,
              "autonomous request ABI v1 layout changed");
static_assert(sizeof(fullmag_fem_autonomous_orbit_point_v1) == 184,
              "autonomous point ABI v1 layout changed");
static_assert(sizeof(fullmag_fem_autonomous_orbit_summary_v1) == 88,
              "autonomous summary ABI v1 layout changed");

namespace {

constexpr std::size_t kNodeCount = 5;
constexpr std::size_t kActiveSpinCount = 4;
constexpr std::size_t kFieldLength = 3u * kNodeCount;
constexpr std::size_t kSeedPhases = 32;
constexpr std::size_t kOutputPhases = 64;
constexpr double kMu0 = 1.2566370614359173e-6;
constexpr double kHbar = 1.054571817e-34;
constexpr double kElectronCharge = 1.602176634e-19;
constexpr double kMs = 8.0e5;
constexpr double kGamma = 2.211e5;
constexpr double kAlpha = 0.05;
constexpr double kField = 1.0e5;
constexpr double kThickness = 1.3e-9;
constexpr double kCone = 0.83;
constexpr double kOmega = kGamma * kField;
constexpr double kJCpp =
    2.0 * kElectronCharge * kMu0 * kMs * kThickness * kAlpha * kField / kHbar;
constexpr double kJSot = -kJCpp;
constexpr double kEdge = 12.0e-9;
constexpr double kPi = 3.1415926535897932384626433832795;

const std::array<double, kFieldLength> kNodes{
    0.0, 0.0, 0.0,
    kEdge, 0.0, 0.0,
    0.0, kEdge, 0.0,
    0.0, 0.0, kEdge,
    0.0, 0.0, -kEdge,
};
const std::array<uint32_t, 8> kCellNodes{0, 1, 2, 3, 0, 2, 1, 4};
const std::array<uint32_t, 2> kCellTypes{FULLMAG_FEM_CELL_TET4, FULLMAG_FEM_CELL_TET4};
const std::array<uint32_t, 3> kCellOffsets{0, 4, 8};
const std::array<uint64_t, 2> kCellOrdinals{0, 1};
const std::array<uint32_t, 2> kElementMarkers{1, 0};
const std::array<uint32_t, 18> kFacetNodes{
    0, 1, 3, 0, 3, 2, 1, 2, 3,
    0, 1, 4, 0, 4, 2, 2, 1, 4,
};
const std::array<uint32_t, 6> kFacetMarkers{1, 1, 1, 1, 1, 1};
const std::array<uint32_t, 6> kFacetTypes{
    FULLMAG_FEM_FACET_TRI3, FULLMAG_FEM_FACET_TRI3,
    FULLMAG_FEM_FACET_TRI3, FULLMAG_FEM_FACET_TRI3,
    FULLMAG_FEM_FACET_TRI3, FULLMAG_FEM_FACET_TRI3,
};
const std::array<uint32_t, 6> kFacetRoles{
    FULLMAG_FEM_FACET_ROLE_EXTERIOR, FULLMAG_FEM_FACET_ROLE_EXTERIOR,
    FULLMAG_FEM_FACET_ROLE_EXTERIOR, FULLMAG_FEM_FACET_ROLE_EXTERIOR,
    FULLMAG_FEM_FACET_ROLE_EXTERIOR, FULLMAG_FEM_FACET_ROLE_EXTERIOR,
};
const std::array<uint32_t, 7> kFacetOffsets{0, 3, 6, 9, 12, 15, 18};
const std::array<uint64_t, 6> kFacetOrdinals{0, 1, 2, 3, 4, 5};
const std::array<uint8_t, kNodeCount> kCppActiveNodeMask{1, 1, 1, 1, 0};
const std::array<uint8_t, 2> kCppActiveElementMask{1, 0};
const std::array<uint8_t, kNodeCount> kSotActiveNodeMask{1, 1, 1, 1, 0};

void check(bool condition, const char *message) {
    if (!condition) {
        std::fprintf(stderr, "autonomous_orbit_abi_contract: %s\n", message);
        std::exit(1);
    }
}
enum class TorqueKind { none, cpp, sot };

fullmag_fem_plan_desc macrospin_plan(
    TorqueKind torque,
    const std::array<double, kFieldLength> &reference,
    double current_density) {
    fullmag_fem_plan_desc plan{};
    plan.mesh.abi_version = FULLMAG_FEM_MESH_DESC_ABI_VERSION;
    plan.mesh.struct_size = sizeof(fullmag_fem_mesh_desc);
    plan.mesh.nodes_xyz = kNodes.data();
    plan.mesh.nodes_xyz_len = kNodes.size();
    plan.mesh.cell_types = kCellTypes.data();
    plan.mesh.cell_types_len = kCellTypes.size();
    plan.mesh.cell_offsets = kCellOffsets.data();
    plan.mesh.cell_offsets_len = kCellOffsets.size();
    plan.mesh.cell_nodes = kCellNodes.data();
    plan.mesh.cell_nodes_len = kCellNodes.size();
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
    plan.mesh.facet_nodes = kFacetNodes.data();
    plan.mesh.facet_nodes_len = kFacetNodes.size();
    plan.mesh.facet_global_ordinals = kFacetOrdinals.data();
    plan.mesh.facet_global_ordinals_len = kFacetOrdinals.size();
    plan.mesh.facet_markers = kFacetMarkers.data();
    plan.mesh.facet_markers_len = kFacetMarkers.size();

    plan.material.saturation_magnetisation = kMs;
    plan.material.exchange_stiffness = 1.3e-11;
    plan.material.damping = kAlpha;
    plan.material.gyromagnetic_ratio = kGamma;
    plan.fe_order = 1;
    plan.hmax = kEdge;
    plan.precision = FULLMAG_FEM_PRECISION_DOUBLE;
    plan.integrator = FULLMAG_FEM_INTEGRATOR_HEUN;
    plan.enable_exchange = 1;
    plan.enable_demag = 0;
    plan.use_consistent_mass = 0;
    plan.initial_magnetization_xyz = reference.data();
    plan.initial_magnetization_len = reference.size();
    plan.dt_seconds = 1.0e-14;
    plan.gpu_device_index = -1;
    plan.mfem_device_string = "cpu";
    plan.has_external_field = 1;
    plan.external_field_am[2] = kField;
    plan.has_precession_enabled = 1;
    plan.precession_enabled = 1;

    if (torque == TorqueKind::cpp) {
        plan.has_slonczewski_stt = 1;
        plan.stt_degree = 1.0;
        plan.stt_spin_polarization[2] = 1.0;
        plan.stt_lambda = 1.0;
        plan.stt_free_layer_thickness = kThickness;
        plan.stt_formula_version = FULLMAG_FEM_STT_FORMULA_SLONCZEWSKI_V2;
        plan.stt_realization_version =
            FULLMAG_FEM_STT_REALIZATION_SLONCZEWSKI_THIN_LAYER_V1;
        // The current follows the tilted stack normal. Its spin
        // polarization remains +z, so the exact solution is unchanged.
        const double n = 1.0 / std::sqrt(21.0);
        for (unsigned int i = 0u; i < 3u; ++i) {
            plan.stt_stack_normal[i] = n * (1u << i);
            plan.stt_current_density_am2[i] = current_density * plan.stt_stack_normal[i];
        }
        plan.stt_active_node_mask = kCppActiveNodeMask.data();
        plan.stt_active_node_mask_len = kCppActiveNodeMask.size();
        plan.stt_active_element_mask = kCppActiveElementMask.data();
        plan.stt_active_element_mask_len = kCppActiveElementMask.size();
    } else if (torque == TorqueKind::sot) {
        plan.has_prescribed_sot = 1;
        plan.sot_formula_version = FULLMAG_FEM_SOT_FORMULA_PRESCRIBED_V1;
        plan.sot_current_density_am2 = current_density;
        plan.sot_xi_dl = 1.0;
        plan.sot_xi_fl = 0.0;
        plan.sot_thickness = kThickness;
        plan.sot_envelope_value = 1.0;
        plan.sot_sigma[2] = 1.0;
        plan.sot_active_node_mask = kSotActiveNodeMask.data();
        plan.sot_active_node_mask_len = kSotActiveNodeMask.size();
    }
    return plan;
}

struct TraceState {
    std::array<double, kOutputPhases * kFieldLength> frames{};
    std::uint64_t callbacks = 0;
    double expected_current = 0.0;
    bool valid = true;
};

int accept_point(
    void *user_data,
    const fullmag_fem_autonomous_orbit_point_v1 *point,
    const double *samples,
    uint64_t samples_len) {
    auto &trace = *static_cast<TraceState *>(user_data);
    if (point == nullptr || samples == nullptr) {
        trace.valid = false;
        return FULLMAG_FEM_AUTONOMOUS_ORBIT_CALLBACK_ERROR;
    }
    check(point->abi_version == FULLMAG_FEM_AUTONOMOUS_ORBIT_POINT_ABI_V1 &&
              point->struct_size == sizeof(*point),
          "point layout must match ABI v1");
    check(point->point_kind == FULLMAG_FEM_AUTONOMOUS_ORBIT_POINT_SINGLE_FIXED_CURRENT &&
              point->point_index == 0u && point->accepted_palc_step == 0u,
          "single-current solve must publish exactly one indexed fixed-current point");
    check(point->current_direction == 0 && point->attempt_count == 1u &&
              point->retry_count == 0u &&
              point->accepted_arc_step == 0.0 && point->cumulative_arclength == 0.0,
          "single-current point continuation metadata must be zeroed");
    check(point->node_count == kNodeCount && point->active_spin_count == kActiveSpinCount &&
              point->output_phase_count == kOutputPhases &&
              point->phase_samples == 64u && point->validation_samples == 129u,
          "point must report the resolved full-mesh and off-grid phase grids");
    check(point->fundamental_period_verified == 1u &&
              std::abs(point->angular_frequency_rad_s / kOmega - 1.0) < 2e-7,
          "CPP/SOT signed-current mapping must recover the independent macrospin frequency");
    check(std::abs(point->current_density_a_per_m2 - trace.expected_current) <=
              64.0 * std::numeric_limits<double>::epsilon() *
                  std::abs(trace.expected_current),
          "ABI current must retain the canonical signed CPP projection or SOT scalar");
    check(std::abs(point->frequency_scale_rad_s - point->angular_frequency_rad_s) < 1e-10 &&
              point->current_scale_a_per_m2 == std::abs(trace.expected_current),
          "single-point scales must be the solved frequency and absolute current");
    check(std::isfinite(point->relative_llgs_residual) &&
              point->relative_llgs_residual <= 1e-8 &&
              std::isfinite(point->maximum_relative_tangency_tau) &&
              point->maximum_relative_tangency_tau <= 1e-10 &&
              std::isfinite(point->projected_residual) && point->projected_residual <= 1e-8,
          "callback must run after off-grid LLGS, tangency, and projected residual certificates");
    check(std::isfinite(point->gilbert_work_power_w) &&
              std::isfinite(point->current_work_power_w) &&
              std::isfinite(point->relative_power_imbalance) &&
              point->relative_power_imbalance <= 1e-6,
          "callback must include independently certified Gilbert and current work powers");
    check(samples_len == kOutputPhases * kFieldLength,
          "sample buffer length is a count of full-mesh doubles");
    for (std::size_t phase = 0; phase < kOutputPhases; ++phase) {
        const double *m = samples + phase * kFieldLength;
        for (std::size_t node = 0; node < kActiveSpinCount; ++node) {
            const double *mi = m + 3u * node;
            check(std::abs(std::hypot(mi[0], mi[1], mi[2]) - 1.0) < 2e-8,
                  "every full-grid output spin must be normalized");
            check(std::abs(mi[2] - std::cos(kCone)) < 2e-6 &&
                      std::abs(std::hypot(mi[0], mi[1]) - std::sin(kCone)) < 2e-6,
                  "full-grid samples must reproduce the analytical cone independent of phase origin");
            if (node != 0u) {
                const double *first = m;
                check(std::max({std::abs(mi[0] - first[0]),
                                std::abs(mi[1] - first[1]),
                                std::abs(mi[2] - first[2])}) < 2e-8,
                      "the uniform tetrahedral orbit must remain spatially uniform");
            }
        }
        const double *air = m + 3u * (kNodeCount - 1u);
        check(air[0] == 0.0 && air[1] == 0.0 && air[2] == 0.0,
              "the explicitly unselected air node must remain zero in full-grid samples");
    }
    std::copy_n(samples, trace.frames.size(), trace.frames.begin());
    ++trace.callbacks;
    return FULLMAG_FEM_AUTONOMOUS_ORBIT_CALLBACK_CONTINUE;
}

void make_seed(std::vector<double> &seed, double cone = kCone) {
    seed.resize(kSeedPhases * kFieldLength);
    for (std::size_t phase = 0; phase < kSeedPhases; ++phase) {
        const double angle = 2.0 * kPi * static_cast<double>(phase) /
            static_cast<double>(kSeedPhases);
        for (std::size_t node = 0; node < kActiveSpinCount; ++node) {
            double *m = seed.data() + phase * kFieldLength + 3u * node;
            m[0] = std::sin(cone) * std::cos(angle);
            m[1] = std::sin(cone) * std::sin(angle);
            m[2] = std::cos(cone);
        }
    }
}

int interrupt_now(void *user_data) {
    ++*static_cast<int *>(user_data);
    return 1;
}

fullmag_fem_floquet_hill_request_v1 hill_request(
    fullmag_fem_floquet_hill_orbit_kind_v1 kind, const double *orbit,
    std::size_t phase_count, double omega) {
    fullmag_fem_floquet_hill_request_v1 request{};
    request.abi_version = FULLMAG_FEM_FLOQUET_HILL_ABI_V1;
    request.struct_size = sizeof(request);
    request.orbit_kind = kind;
    request.hill_harmonics = 3;
    request.num_exponents = 2;
    request.phase_count = phase_count;
    request.node_count = kNodeCount;
    request.active_node_count = kActiveSpinCount;
    request.orbit_m_xyz = orbit;
    request.orbit_len = phase_count * kFieldLength;
    request.angular_frequency_rad_s = omega;
    request.orbit_residual_rtol = 1.e-8;
    request.hill_residual_rtol = 1.e-8;
    request.replica_convergence_rtol = 1.e-5;
    request.replica_shift_rtol = 1.e-5;
    request.max_outer_harmonic_fraction = 1.e-3;
    request.goldstone_multiplier_tol = 1.e-6;
    return request;
}

void verify_larmor_exchange_spectrum(double ratio, bool equatorial_ku2 = false) {
    std::array<double, kFieldLength> reference{};
    for (std::size_t node = 0; node < kActiveSpinCount; ++node) {
        reference[3u * node + 2u] = 1.0;
    }
    auto plan = macrospin_plan(TorqueKind::none, reference, 0.0);
    plan.material.damping = 0.0;
    // The right tetrahedron with lumped mass has the spectrum
    // (4 / a^2) * {0, 1, 1, 4}. The adjacent air cell contributes no mass.
    plan.external_field_am[2] = 8.0 * plan.material.exchange_stiffness /
        (kMu0 * kMs * kEdge * kEdge * ratio);
    if (equatorial_ku2) {
        // Both the cubic field and its derivative vanish at m_z = 0.
        // An order-one secant would give a spurious 0.2 H0 derivative.
        plan.has_uniaxial_anisotropy = 1;
        plan.uniaxial_anisotropy_k2 = 0.05 * kMu0 * kMs * plan.external_field_am[2];
        plan.anisotropy_axis[2] = 1.0;
    }
    const double omega = kGamma * plan.external_field_am[2];
    std::unique_ptr<fullmag_fem_backend, decltype(&fullmag_fem_backend_destroy)> backend(
        fullmag_fem_backend_create(&plan), fullmag_fem_backend_destroy);
    check(backend != nullptr, fullmag_fem_backend_last_error(nullptr));

    std::vector<double> orbit;
    make_seed(orbit, equatorial_ku2 ? 0.5 * kPi : kCone);
    auto request = hill_request(FULLMAG_FEM_FLOQUET_HILL_ORBIT_CONSERVATIVE_2A,
                                orbit.data(), kSeedPhases, omega);
    constexpr std::size_t count = 2u * kActiveSpinCount;
    request.num_exponents = count;
    std::array<double, 2u * count> exponents{}, multipliers{};
    fullmag_fem_floquet_hill_certificate_v1 result{};
    const int status = fullmag_fem_backend_solve_floquet_hill_v1(
        backend.get(), &request, exponents.data(), exponents.size(),
        multipliers.data(), multipliers.size(), &result);
    check(status == FULLMAG_FEM_OK, fullmag_fem_backend_last_error(backend.get()));
    check(result.exponent_count == count &&
              (result.flags & FULLMAG_FEM_FLOQUET_HILL_CERT_GOLDSTONE_VALID) != 0u,
          "the full 2A tetrahedron spectrum must include the phase mode");

    // In the co-rotating frame only the exchange rotation remains. Sort
    // by principal frequency to check multiplicities independently of rank.
    std::array<std::size_t, count> order{};
    for (std::size_t i = 0; i < count; ++i) {
        order[i] = i;
        check(std::isfinite(exponents[2*i]) && std::isfinite(exponents[2*i+1]) &&
                  std::isfinite(multipliers[2*i]) && std::isfinite(multipliers[2*i+1]),
              "non-finite Larmor spectrum");
    }
    std::sort(order.begin(), order.end(), [&](std::size_t a, std::size_t b) {
        return exponents[2*a+1] < exponents[2*b+1];
    });
    const double r = std::remainder(ratio, 1.0);
    const std::array<double, count> frequencies{-4*r, -r, -r, 0.0, 0.0, r, r, 4*r};
    double max_rate = 0.0;
    double max_frequency_error = 0.0;
    double max_error = 0.0;
    for (std::size_t i = 0; i < count; ++i) {
        const auto j = order[i];
        const double angle = 2.0 * kPi * frequencies[i];
        max_rate = std::max(max_rate, std::abs(exponents[2*j]) / omega);
        max_frequency_error = std::max(max_frequency_error,
            std::abs(exponents[2*j+1] / omega - frequencies[i]));
        max_error = std::max(max_error, std::hypot(multipliers[2*j] - std::cos(angle),
                                                  multipliers[2*j+1] - std::sin(angle)));
    }
    std::printf("Larmor P1 r=%.1f max_abs_re_over_omega=%.12e max_multiplier_error=%.12e "
                "max_frequency_error=%.12e refinement=%.12e shift=%.12e\n",
                ratio, max_rate, max_error, max_frequency_error,
                result.spectrum_refinement_relative_error,
                result.replica_shift_relative_error);
    check(max_rate < 1.e-8, "undamped exchange acquired a resolved Floquet growth or decay");
    check(max_frequency_error < 1.e-8,
          "incorrect principal frequencies or multiplicities in the P1 exchange spectrum");
    check(max_error < 2.0 * kPi * 1.e-8,
          "the P1 exchange multipliers disagree with the rotating-frame solution");
}

void verify_autonomous_linearization(
    fullmag_fem_backend *backend, const TraceState &trace, double current, double omega) {
    // At lambda=1 with no anisotropy the gain balances Gilbert loss for
    // every cone angle. Time shift and cone angle are both neutral. The
    // spatial exchange modes retain strictly negative growth.
    auto request = hill_request(FULLMAG_FEM_FLOQUET_HILL_ORBIT_AUTO_OSCILLATOR_2C,
                                trace.frames.data(), kOutputPhases, omega);
    std::array<double, 4> exponents{}, multipliers{};
    fullmag_fem_floquet_hill_certificate_v1 result{};
    auto solve = [&](double signed_j) {
        return fullmag_fem_backend_solve_dc_floquet_hill_v1(
            backend, &request, signed_j, exponents.data(), exponents.size(),
            multipliers.data(), multipliers.size(), &result);
    };
    check(fullmag_fem_backend_solve_floquet_hill_v1(
              backend, &request, exponents.data(), exponents.size(),
              multipliers.data(), multipliers.size(), &result) == FULLMAG_FEM_ERR_INVALID,
          "field-only API cannot certify a DC-driven source");
    check(solve(-current) == FULLMAG_FEM_ERR_INVALID,
          "2C source with reversed current was accepted");
    check(solve(1.05 * current) != FULLMAG_FEM_OK,
          "2C current mismatch did not fail the full orbit recheck");
    request.orbit_kind = FULLMAG_FEM_FLOQUET_HILL_ORBIT_DRIVEN_2B;
    check(solve(current) == FULLMAG_FEM_ERR_INVALID,
          "forced 2B orbit accepted by autonomous ABI");
    request.orbit_kind = FULLMAG_FEM_FLOQUET_HILL_ORBIT_AUTO_OSCILLATOR_2C;
    request.drive_cos_a_per_m_xyz[0] = 100.0;
    check(solve(current) != FULLMAG_FEM_OK, "2C orbit with extra RF drive was accepted");
    request.drive_cos_a_per_m_xyz[0] = 0.0;
    const int status = solve(current);
    check(status == FULLMAG_FEM_OK, fullmag_fem_backend_last_error(backend));
    constexpr unsigned required =
        FULLMAG_FEM_FLOQUET_HILL_CERT_DC_TORQUE |
        FULLMAG_FEM_FLOQUET_HILL_CERT_GOLDSTONE_CHECKED |
        FULLMAG_FEM_FLOQUET_HILL_CERT_GOLDSTONE_VALID |
        FULLMAG_FEM_FLOQUET_HILL_CERT_ORBIT_RESIDUAL_VALID |
        FULLMAG_FEM_FLOQUET_HILL_CERT_HILL_RESIDUAL_VALID |
        FULLMAG_FEM_FLOQUET_HILL_CERT_REPLICA_CONVERGENCE_VALID |
        FULLMAG_FEM_FLOQUET_HILL_CERT_REPLICA_SHIFT_VALID;
    check(result.flags == required && result.exponent_count == 2u,
          "2C spectrum needs a full LLGS certificate and an autonomous phase line");
    for (std::size_t k = 0; k < 2; ++k) {
        check(std::hypot(multipliers[2*k] - 1.0, multipliers[2*k+1]) < 1.e-6,
              "an angle-independent balanced CPP or SOT must retain both neutral lines");
    }
}

void run_signed_torque_case(TorqueKind kind, double current_density) {
    std::array<double, kFieldLength> reference{};
    for (std::size_t node = 0; node < kActiveSpinCount; ++node) {
        reference[3u * node + 2u] = 1.0;
    }
    auto plan = macrospin_plan(kind, reference, current_density);
    std::unique_ptr<fullmag_fem_backend, decltype(&fullmag_fem_backend_destroy)> backend(
        fullmag_fem_backend_create(&plan), fullmag_fem_backend_destroy);
    check(backend != nullptr, fullmag_fem_backend_last_error(nullptr));

    std::vector<double> seed;
    make_seed(seed);
    fullmag_fem_autonomous_orbit_request_v1 request{};
    request.abi_version = FULLMAG_FEM_AUTONOMOUS_ORBIT_ABI_V1;
    request.struct_size = sizeof(request);
    request.precision = FULLMAG_FEM_PRECISION_DOUBLE;
    request.harmonics = 1;
    request.seed_phase_count = kSeedPhases;
    request.phase_samples = 64;
    request.validation_samples = 129;
    request.output_phase_count = kOutputPhases;
    request.max_iterations = 100;
    request.max_branch_steps = 0;
    request.node_count = kNodeCount;
    request.reference_m_xyz = reference.data();
    request.reference_len = reference.size();
    request.first_seed_m_xyz = seed.data();
    request.first_seed_len = seed.size();
    request.first_current_density_a_per_m2 = current_density;
    request.first_frequency_seed_rad_s = kOmega;
    request.newton_rtol = 1e-10;
    request.llgs_residual_rtol = 1e-8;
    request.power_balance_rtol = 1e-6;
    request.physics_fingerprint_sha256[0] = 0x42;

    TraceState trace{};
    trace.expected_current = current_density;
    fullmag_fem_autonomous_orbit_summary_v1 summary{};
    const int status = fullmag_fem_backend_trace_autonomous_orbit_v1(
        backend.get(), &request, accept_point, &trace, &summary);
    check(status == FULLMAG_FEM_OK, fullmag_fem_backend_last_error(backend.get()));
    check(trace.valid && trace.callbacks == 1u,
          "the public ABI must deliver its certified single orbit exactly once");
    check(summary.abi_version == FULLMAG_FEM_AUTONOMOUS_ORBIT_SUMMARY_ABI_V1 &&
              summary.struct_size == sizeof(summary) &&
              summary.branch_status == FULLMAG_FEM_AUTONOMOUS_ORBIT_BRANCH_COMPLETED &&
              summary.last_solver_status == FULLMAG_FEM_AUTONOMOUS_ORBIT_SOLVER_SUCCESS &&
              summary.accepted_point_count == 1u &&
              summary.accepted_palc_step_count == 0u &&
              summary.retry_count == 0u && summary.has_certified_point == 1u &&
              summary.reserved == 0u,
          "single-orbit summary must report a complete certified point");
    verify_autonomous_linearization(backend.get(), trace, current_density,
                                     summary.last_angular_frequency_rad_s);
    std::array<double, kFieldLength> accepted{};
    check(fullmag_fem_backend_copy_field_f64(
              backend.get(), FULLMAG_FEM_OBSERVABLE_M,
              accepted.data(), accepted.size()) == FULLMAG_FEM_OK &&
              accepted == reference,
          "autonomous orbit callbacks must not overwrite accepted magnetization");

    const auto reject_publication =
        [](void *attempts, const fullmag_fem_autonomous_orbit_point_v1 *,
           const double *, uint64_t) -> int {
            ++*static_cast<int *>(attempts);
            return FULLMAG_FEM_AUTONOMOUS_ORBIT_CALLBACK_ERROR;
        };
    int attempts = 0;
    check(fullmag_fem_backend_trace_autonomous_orbit_v1(
              backend.get(), &request, reject_publication, &attempts, &summary) ==
                  FULLMAG_FEM_ERR_INTERNAL &&
              attempts == 1 &&
              summary.branch_status == FULLMAG_FEM_AUTONOMOUS_ORBIT_BRANCH_CALLBACK_FAILED &&
              summary.last_solver_status == FULLMAG_FEM_AUTONOMOUS_ORBIT_SOLVER_CALLBACK_FAILED &&
              summary.has_certified_point == 0u && summary.accepted_point_count == 0u &&
              summary.last_angular_frequency_rad_s == 0.0 &&
              summary.last_current_density_a_per_m2 == 0.0,
          "a failed output callback must not commit an orbit in the summary");

    const auto full_output = request.output_phase_count;
    request.output_phase_count = 2 * request.harmonics;
    check(fullmag_fem_backend_trace_autonomous_orbit_v1(
              backend.get(), &request, accept_point, &trace, &summary) == FULLMAG_FEM_ERR_INVALID &&
              trace.callbacks == 1u,
          "undersampled output must be rejected before the callback");
    request.output_phase_count = full_output;
    request.first_current_density_a_per_m2 *= 1.01;
    TraceState mismatch{};
    mismatch.expected_current = current_density;
    const int mismatch_status = fullmag_fem_backend_trace_autonomous_orbit_v1(
        backend.get(), &request, accept_point, &mismatch, &summary);
    accepted.fill(0.0);
    check(mismatch_status == FULLMAG_FEM_ERR_INVALID && mismatch.callbacks == 0u &&
              fullmag_fem_backend_copy_field_f64(
                  backend.get(), FULLMAG_FEM_OBSERVABLE_M,
                  accepted.data(), accepted.size()) == FULLMAG_FEM_OK &&
              accepted == reference,
          "request J0 mismatch must fail before callback without mutating state");

    request.first_current_density_a_per_m2 = current_density;
    int poll_count = 0;
    check(fullmag_fem_backend_set_interrupt_poll(
              backend.get(), interrupt_now, &poll_count) == FULLMAG_FEM_OK,
          "failed to install the native interrupt poll");
    TraceState interrupted_trace{};
    interrupted_trace.expected_current = current_density;
    check(fullmag_fem_backend_trace_autonomous_orbit_v1(
              backend.get(), &request, accept_point, &interrupted_trace, &summary) ==
              FULLMAG_FEM_ERR_INTERRUPTED &&
              summary.branch_status == FULLMAG_FEM_AUTONOMOUS_ORBIT_BRANCH_CANCELLED &&
              summary.last_solver_status == FULLMAG_FEM_AUTONOMOUS_ORBIT_SOLVER_CANCELLED &&
              interrupted_trace.callbacks == 0u,
          "native interruption must publish no unverified point");
    check(fullmag_fem_backend_set_interrupt_poll(
              backend.get(), nullptr, nullptr) == FULLMAG_FEM_OK,
          "failed to clear the native interrupt poll");
    accepted.fill(0.0);
    check(fullmag_fem_backend_copy_field_f64(
              backend.get(), FULLMAG_FEM_OBSERVABLE_M,
              accepted.data(), accepted.size()) == FULLMAG_FEM_OK &&
              accepted == reference,
          "interruption must preserve accepted magnetization");
}


void exercise_cpp_target_mask_contract() {
    using fullmag::fem::Context;
    using fullmag::fem::nonlinear::FemOrbitField;

    auto make_context = [](Context &context) {
        context.base_plan.fe_order = 1;
        context.base_plan.precision = FULLMAG_FEM_PRECISION_DOUBLE;
        context.base_plan.precession_enabled = true;
        context.mesh.n_nodes = 6;
        context.mesh.n_elements = 3;
        context.mesh.cell_offsets = {0, 4, 8, 12};
        context.mesh.cell_nodes = {0, 1, 2, 3, 1, 2, 3, 4, 0, 2, 1, 5};
        context.mesh.magnetic_element_mask = {1, 1, 0};
        context.mesh.magnetic_node_mask = {1, 1, 1, 1, 1, 0};
        context.stt.slonczewski_enabled = true;
        context.stt.current_density_am2 = {0.0, 0.0, kJCpp};
        context.stt.stack_normal = {0.0, 0.0, 1.0};
        context.stt.formula_version = FULLMAG_FEM_STT_FORMULA_SLONCZEWSKI_V2;
        context.stt.realization_version =
            FULLMAG_FEM_STT_REALIZATION_SLONCZEWSKI_THIN_LAYER_V1;
        context.stt.degree = 1.0;
        context.stt.free_layer_thickness = kThickness;
        context.stt.active_node_mask = {1, 1, 1, 1, 0, 0};
        context.stt.active_element_mask = {1, 0, 0};
    };

    {
        Context context{};
        make_context(context);
        FemOrbitField field(context);
        std::string error;
        check(!field.prepare_autonomous(error) &&
                  error.find("initialized FEM CPU P1 FP64") != std::string::npos,
              "partial CPP selection, air=false, and exact selected-element vertex union must pass mask validation");
    }
    {
        Context context{};
        make_context(context);
        // Subtracting |J|^2 - (J.n)^2 spuriously reports a ~1e-8
        // transverse fraction for this exactly aligned FP64 direction.
        const double a = 1.0 / std::sqrt(21.0);
        context.stt.stack_normal = {a, 2.0 * a, 4.0 * a};
        for (double signed_j : {2.0e11, -2.0e11}) {
            for (std::size_t axis = 0u; axis < 3u; ++axis) {
                context.stt.current_density_am2[axis] =
                    signed_j * context.stt.stack_normal[axis];
            }
            FemOrbitField field(context);
            std::string error;
            check(!field.prepare_autonomous(error) &&
                      error.find("initialized FEM CPU P1 FP64") != std::string::npos,
                  "both signs of a collinear oblique CPP current must reach FEM setup");
        }
    }
    {
        Context context{};
        make_context(context);
        context.stt.current_density_am2[0] = 1.e-9 * kJCpp;
        FemOrbitField field(context);
        std::string error;
        check(!field.prepare_autonomous(error) &&
                  error.find("normalized stack normal") != std::string::npos,
              "an actual transverse current must not disappear by cancellation");
    }
    {
        Context context{};
        make_context(context);
        context.stt.active_node_mask = {1, 1, 1, 0, 0, 0};
        FemOrbitField field(context);
        std::string error;
        check(!field.prepare_autonomous(error) &&
                  error.find("active-node mask") != std::string::npos,
              "a CPP active-node mask that is not the selected magnetic-element vertex union must be rejected");
    }
    {
        Context context{};
        make_context(context);
        context.stt.active_element_mask = {0, 0, 1};
        context.stt.active_node_mask = {0, 0, 0, 0, 0, 1};
        FemOrbitField field(context);
        std::string error;
        check(!field.prepare_autonomous(error) &&
                  error.find("magnetic element") != std::string::npos,
              "a CPP active-element mask selecting air must be rejected");
    }
}

} // namespace

int main() {
    run_signed_torque_case(TorqueKind::cpp, kJCpp);
    run_signed_torque_case(TorqueKind::sot, kJSot);
    exercise_cpp_target_mask_contract();
    verify_larmor_exchange_spectrum(1000.1);
    verify_larmor_exchange_spectrum(50000.1);
    verify_larmor_exchange_spectrum(1.1, true);
    std::puts("PASS: fem_autonomous_llgs_orbit_abi");
    return 0;
}
