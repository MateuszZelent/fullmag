#pragma once

#include "forced_bloch_demag_fixture.hpp"
#include "fullmag_fem_driven_orbit.h"
#include "fullmag_fem_floquet_hill.h"

#include <algorithm>
#include <array>
#include <cmath>
#include <complex>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <limits>
#include <memory>

namespace fullmag::fem::test::driven_cell {

constexpr double kMu0 = 1.2566370614359173e-6;
constexpr double kGamma0 = 2.211e5;
constexpr double kPi = 3.1415926535897932384626433832795;

inline void check(bool valid, const char *message) {
    if (!valid) {
        std::fprintf(stderr, "forced_bloch_demag_contract: %s\n", message);
        std::exit(1);
    }
}

namespace cell = forced_bloch_demag;

constexpr std::size_t kCellNodes = cell::kCoordinates.size() / 3;
constexpr std::size_t kMagneticNodes = 30;
constexpr std::size_t kCellPhases = 32;
constexpr double kPumpOmega = 2.0 * kPi * 13.9e9;
constexpr double kEndOmega = 2.0 * kPi * 14.0e9;

// Reconstruct the public example's P1 mesh and Dirichlet airbox. Keep all
// storage referenced by the plan alive for both the orbit and Hill calls.
struct PeriodicCell {
    static constexpr std::size_t cells = cell::kTetrahedra.size() / 4;
    static constexpr std::size_t faces = cell::kTriangles.size() / 3;
    std::array<uint32_t, cells> cell_types{}, materials{};
    std::array<uint32_t, cells + 1> cell_offsets{};
    std::array<uint64_t, cells> cell_ids{};
    std::array<uint32_t, faces> face_types{}, roles{};
    std::array<uint32_t, faces + 1> face_offsets{};
    std::array<double, 3 * kCellNodes> initial{};

    fullmag_fem_plan_desc make_plan() {
        cell_types.fill(FULLMAG_FEM_CELL_TET4);
        std::fill_n(materials.begin(), 60, 1u);
        for (std::size_t i = 0; i < cells; ++i) {
            cell_ids[i] = i;
            cell_offsets[i + 1] = 4 * (i + 1);
        }
        face_types.fill(FULLMAG_FEM_FACET_TRI3);
        for (std::size_t i = 0; i < faces; ++i) {
            face_offsets[i + 1] = 3 * (i + 1);
            const auto marker = cell::kMarkers[i];
            roles[i] = marker == 10 ? FULLMAG_FEM_FACET_ROLE_MATERIAL_INTERFACE :
                marker == 99 ? FULLMAG_FEM_FACET_ROLE_EXTERIOR : FULLMAG_FEM_FACET_ROLE_PERIODIC_SEAM;
        }
        for (std::size_t i = 0; i < kMagneticNodes; ++i) initial[3 * i + 2] = 1.0;

        fullmag_fem_plan_desc plan{};
        auto &mesh = plan.mesh;
        mesh.abi_version = FULLMAG_FEM_MESH_DESC_ABI_VERSION;
        mesh.struct_size = sizeof(mesh);
        mesh.nodes_xyz = cell::kCoordinates.data();
        mesh.nodes_xyz_len = cell::kCoordinates.size();
        mesh.cell_types = cell_types.data();
        mesh.cell_types_len = cell_types.size();
        mesh.cell_offsets = cell_offsets.data();
        mesh.cell_offsets_len = cell_offsets.size();
        mesh.cell_nodes = cell::kTetrahedra.data();
        mesh.cell_nodes_len = cell::kTetrahedra.size();
        mesh.cell_global_ordinals = cell_ids.data();
        mesh.cell_global_ordinals_len = cell_ids.size();
        mesh.cell_markers = materials.data();
        mesh.cell_markers_len = materials.size();
        mesh.facet_types = face_types.data();
        mesh.facet_types_len = face_types.size();
        mesh.facet_roles = roles.data();
        mesh.facet_roles_len = roles.size();
        mesh.facet_offsets = face_offsets.data();
        mesh.facet_offsets_len = face_offsets.size();
        mesh.facet_nodes = cell::kTriangles.data();
        mesh.facet_nodes_len = cell::kTriangles.size();
        mesh.facet_global_ordinals = cell::kFacetIds.data();
        mesh.facet_global_ordinals_len = cell::kFacetIds.size();
        mesh.facet_markers = cell::kMarkers.data();
        mesh.facet_markers_len = cell::kMarkers.size();
        mesh.periodic_node_pairs = cell::kPairs.data();
        mesh.periodic_node_pairs_len = cell::kPairs.size();
        mesh.periodic_boundary_pair_markers = cell::kSeams.data();
        mesh.periodic_boundary_pair_markers_len = cell::kSeams.size();
        plan.material.saturation_magnetisation = 140.0e3;
        plan.material.exchange_stiffness = 3.7e-12;
        plan.material.damping = 0.024;
        plan.material.gyromagnetic_ratio = kGamma0;
        plan.fe_order = 1;
        plan.hmax = 14.0e-9;
        plan.precision = FULLMAG_FEM_PRECISION_DOUBLE;
        plan.integrator = FULLMAG_FEM_INTEGRATOR_HEUN;
        plan.enable_exchange = 1;
        plan.enable_demag = 1;
        plan.initial_magnetization_xyz = initial.data();
        plan.initial_magnetization_len = initial.size();
        plan.dt_seconds = 1e-14;
        plan.gpu_device_index = -1;
        plan.mfem_device_string = "cpu";
        plan.has_external_field = 1;
        plan.external_field_am[2] = 0.32 / kMu0;
        plan.has_precession_enabled = 1;
        plan.precession_enabled = 1;
        plan.air_box_factor = 3.0;
        plan.demag_realization = FULLMAG_FEM_DEMAG_AIRBOX_DIRICHLET;
        plan.poisson_boundary_marker = 99;
        plan.demag_solver.solver = FULLMAG_FEM_LINEAR_SOLVER_CG;
        plan.demag_solver.preconditioner = FULLMAG_FEM_PRECONDITIONER_AMG;
        plan.demag_solver.relative_tolerance = 1e-12;
        plan.demag_solver.max_iterations = 1000;
        return plan;
    }
};

struct CellTrace {
    std::array<double, kCellPhases * 3 * kCellNodes> pump{};
    uint64_t accepted = 0;
    bool complete = false;
};

inline int accept_cell_point(
    void *user_data,
    const fullmag_fem_driven_orbit_point_v1 *point,
    const double *samples,
    uint64_t count) {
    auto &trace = *static_cast<CellTrace *>(user_data);
    check(point && samples && point->abi_version == FULLMAG_FEM_DRIVEN_ORBIT_POINT_ABI_V1 &&
              point->struct_size == sizeof(*point) && point->point_index == trace.accepted &&
              point->output_phase_count == kCellPhases && point->node_count == kCellNodes &&
              count == trace.pump.size(),
          "expected ordered, full-mesh phase samples for the driven cell");
    check(point->drive_scale == 1.0 && std::isfinite(point->angular_frequency_rad_s) &&
              point->angular_frequency_rad_s > 0.0 && point->relative_gilbert_residual >= 0.0 &&
              point->relative_gilbert_residual <= 1e-8,
          "each point must solve the full Gilbert equation at full drive");
    for (std::size_t phase = 0; phase < kCellPhases; ++phase) {
        const double *frame = samples + phase * 3 * kCellNodes;
        for (std::size_t i = 0; i < kCellNodes; ++i) {
            const double *m = frame + 3 * i;
            const double norm = std::hypot(m[0], m[1], m[2]);
            check(i < kMagneticNodes ? std::abs(norm - 1.0) < 2e-7 : norm == 0.0,
                  "expected unit magnetization in the body and zero in air");
        }
        for (std::size_t i = 0; i < cell::kPairs.size(); i += 2) {
            const double *a = frame + 3 * cell::kPairs[i];
            const double *b = frame + 3 * cell::kPairs[i + 1];
            check(std::equal(a, a + 3, b), "driven source orbit has a discontinuous periodic seam");
        }
    }
    if (trace.accepted == 0) {
        check(point->point_kind == FULLMAG_FEM_DRIVEN_ORBIT_POINT_FIRST_FIXED_FREQUENCY &&
                  std::abs(point->angular_frequency_rad_s - kPumpOmega) <= 1e-12 * kPumpOmega,
              "Floquet source must be point zero at 13.9 GHz");
        std::copy_n(samples, count, trace.pump.begin());
    }
    std::printf("2B point=%llu omega=%.17g residual=%.12g\n",
                static_cast<unsigned long long>(trace.accepted), point->angular_frequency_rad_s,
                point->relative_gilbert_residual);
    ++trace.accepted;
    trace.complete = point->caller_may_complete && point->angular_frequency_rad_s >= kEndOmega;
    return trace.complete ? FULLMAG_FEM_DRIVEN_ORBIT_CALLBACK_COMPLETE
                          : FULLMAG_FEM_DRIVEN_ORBIT_CALLBACK_CONTINUE;
}

template <class Lane>
void verify_cell_spectrum(
    fullmag_fem_backend *backend,
    const fullmag_fem_floquet_hill_request_v1 &hill,
    const cell::Sector &sector) {
    using Complex = std::complex<double>;
    const double q[3] = {sector.q_rad_per_m, 0.0, 0.0};
    std::array<double, 12> mu{}, rho{};
    fullmag_fem_floquet_hill_certificate_v1 cert{};
    const int status = Lane::solve(
        backend, &hill, q, mu.data(), mu.size(), rho.data(), rho.size(), &cert);
    check(status == FULLMAG_FEM_OK, fullmag_fem_backend_last_error(backend));
    uint32_t flags = FULLMAG_FEM_FLOQUET_HILL_CERT_ORBIT_RESIDUAL_VALID |
        FULLMAG_FEM_FLOQUET_HILL_CERT_HILL_RESIDUAL_VALID |
        FULLMAG_FEM_FLOQUET_HILL_CERT_REPLICA_CONVERGENCE_VALID |
        FULLMAG_FEM_FLOQUET_HILL_CERT_REPLICA_SHIFT_VALID |
        FULLMAG_FEM_FLOQUET_HILL_CERT_PERIODIC_CELL_BLOCH;
    if (q[0] != 0.0) flags |= FULLMAG_FEM_FLOQUET_HILL_CERT_PERIODIC_BLOCH_DEMAG;
    check(cert.abi_version == hill.abi_version && cert.struct_size == sizeof(cert) &&
              cert.flags == flags && cert.goldstone_multiplier_distance == -1.0,
          "expected the signed-Q demag certificate without a driven Goldstone mode");
    // 30 magnetic nodes, 25 independent spins, two tangent directions and
    // nine temporal harmonics at the refined K=4 truncation.
    check(cert.active_node_count == kMagneticNodes && cert.exponent_count == 6 &&
              cert.hill_harmonics == 3 && cert.refinement_hill_harmonics == 4 &&
              cert.complex_matrix_dimension == 2 * 25 * 9 && cert.operator_phase_count == 33 &&
              cert.field_sample_count == 33 * (1 + Lane::samples_per_direction * 50),
          "incorrect periodic Floquet dimension or field sample count");
    const auto bounded = [](double x, double limit) { return x >= 0.0 && x <= limit; };
    check(bounded(cert.maximum_unit_norm_error, 1e-5) &&
              bounded(cert.relative_gilbert_residual, hill.orbit_residual_rtol) &&
              bounded(cert.maximum_hill_relative_residual, hill.hill_residual_rtol) &&
              bounded(cert.spectrum_refinement_relative_error, hill.replica_convergence_rtol) &&
              bounded(cert.replica_shift_relative_error, hill.replica_shift_rtol) &&
              bounded(cert.maximum_outer_harmonic_fraction, hill.max_outer_harmonic_fraction),
          "driven Hill result exceeds the certified tolerances");

    std::array<Complex, 6> measured{};
    double radius = 0.0;
    for (std::size_t i = 0; i < measured.size(); ++i) {
        const Complex exponent(mu[2 * i], mu[2 * i + 1]);
        measured[i] = Complex(rho[2 * i], rho[2 * i + 1]);
        check(std::isfinite(exponent.real()) && std::abs(exponent.imag()) <= 0.5 * kPumpOmega &&
                  std::abs(std::exp((2.0 * kPi / kPumpOmega) * exponent) - measured[i]) < 2e-14,
              "multiplier must match its principal Floquet exponent");
        radius = std::max(radius, std::abs(measured[i]));
        std::printf("2B Q=%.17g mode=%zu mu=(%.17g,%.17g) rho=(%.17g,%.17g)\n",
                    q[0], i, exponent.real(), exponent.imag(), measured[i].real(), measured[i].imag());
    }
    // Six lines permit exhaustive one-to-one matching, independent of order.
    std::array<std::size_t, 6> order{0, 1, 2, 3, 4, 5};
    double best = std::numeric_limits<double>::infinity();
    do {
        double largest = 0.0;
        for (std::size_t i = 0; i < measured.size(); ++i) {
            largest = std::max(largest, std::abs(measured[i] - sector.multipliers[order[i]]));
        }
        best = std::min(best, largest);
    } while (std::next_permutation(order.begin(), order.end()));
    std::printf("2B Q=%.17g radius=%.17g max_error=%.12g llg=%.12g hill=%.12g\n",
                q[0], radius, best, cert.relative_gilbert_residual, cert.maximum_hill_relative_residual);
    check(best <= cell::kTolerance, "driven Hill spectrum differs from independent monodromy");
}

template <class Lane>
void check_periodic_demag_branch() {
    PeriodicCell storage;
    auto plan = storage.make_plan();
    Lane::configure(plan);
    std::unique_ptr<fullmag_fem_backend, decltype(&fullmag_fem_backend_destroy)> backend(
        fullmag_fem_backend_create(&plan), fullmag_fem_backend_destroy);
    check(backend != nullptr, fullmag_fem_backend_last_error(nullptr));

    fullmag_fem_driven_orbit_request_v1 drive{};
    drive.abi_version = FULLMAG_FEM_DRIVEN_ORBIT_ABI_V1;
    drive.struct_size = sizeof(drive);
    drive.harmonics = 3;
    drive.phase_samples = 17;
    drive.validation_samples = 35;
    drive.output_phase_count = kCellPhases;
    drive.max_newton_iterations = 20;
    drive.drive_ramp_steps = 16;
    drive.max_branch_steps = 64;
    drive.node_count = kCellNodes;
    drive.newton_rtol = 1e-10;
    drive.llg_residual_rtol = 1e-8;
    drive.drive_cos_a_per_m_xyz[0] = 1000.0;
    drive.drive_sin_a_per_m_xyz[1] = 1000.0;
    drive.initial_arc_step = 0.002;
    drive.min_arc_step = 1e-5;
    drive.max_arc_step = 0.005;
    drive.first_frequency_rad_s = kPumpOmega;
    drive.second_frequency_rad_s = kPumpOmega + 0.1 * (kPumpOmega * drive.initial_arc_step);
    drive.physics_fingerprint[0] = 0x2b;

    CellTrace trace;
    fullmag_fem_driven_orbit_summary_v1 summary{};
    const int status = Lane::trace(
        backend.get(), &drive, accept_cell_point, &trace, &summary);
    check(status == FULLMAG_FEM_OK, fullmag_fem_backend_last_error(backend.get()));
    check(trace.complete && summary.branch_status == FULLMAG_FEM_DRIVEN_ORBIT_BRANCH_COMPLETED &&
              trace.accepted == summary.accepted_point_count && summary.accepted_palc_step_count > 0,
          "the forced cell must cross 14 GHz by nonlinear continuation");

    fullmag_fem_floquet_hill_request_v1 hill{};
    hill.abi_version = FULLMAG_FEM_FLOQUET_HILL_ABI_V1;
    hill.struct_size = sizeof(hill);
    hill.orbit_kind = FULLMAG_FEM_FLOQUET_HILL_ORBIT_DRIVEN_2B;
    hill.phase_count = kCellPhases;
    hill.node_count = kCellNodes;
    hill.active_node_count = kMagneticNodes;
    hill.num_exponents = 6;
    hill.hill_harmonics = 3;
    hill.orbit_m_xyz = trace.pump.data();
    hill.orbit_len = trace.pump.size();
    hill.angular_frequency_rad_s = kPumpOmega;
    hill.drive_cos_a_per_m_xyz[0] = drive.drive_cos_a_per_m_xyz[0];
    hill.drive_sin_a_per_m_xyz[1] = drive.drive_sin_a_per_m_xyz[1];
    hill.orbit_residual_rtol = drive.llg_residual_rtol;
    hill.hill_residual_rtol = 1e-8;
    hill.replica_convergence_rtol = 1e-5;
    hill.replica_shift_rtol = 1e-5;
    hill.max_outer_harmonic_fraction = 1e-3;
    hill.goldstone_multiplier_tol = 1e-6;
    for (const auto &sector : cell::kSectors) verify_cell_spectrum<Lane>(backend.get(), hill, sector);
}

} // namespace fullmag::fem::test::driven_cell
