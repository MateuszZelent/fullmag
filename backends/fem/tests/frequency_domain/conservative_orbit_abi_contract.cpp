#include "fullmag_fem_nonlinear_orbit.h"
#include "nonlinear_tetrahedron.hpp"

#include <algorithm>
#include <array>
#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <memory>
#include <vector>

namespace {

using namespace fullmag::fem::test::tetrahedron;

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
