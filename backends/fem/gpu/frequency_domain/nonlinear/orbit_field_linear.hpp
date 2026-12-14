#pragma once

#include "gpu/frequency_domain/nonlinear/orbit_field.hpp"

#include <cstddef>
#include <cstdint>
#include <memory>
#include <string>
#include <vector>

namespace fullmag::fem {
struct Context;
}

namespace fullmag::fem::nonlinear::gpu {

struct Workspace;

// Owns reusable CUDA direct field maps for finite P2 demagnetization and one
// signed periodic-cell Bloch sector. Matrix assembly is performed once from
// the source MFEM operators; all factorizations, solves, applications, and
// residual checks run on the selected CUDA device.
class OrbitFieldLinearOps final {
public:
    OrbitFieldLinearOps(Workspace &workspace, std::size_t spin_count);
    ~OrbitFieldLinearOps();

    OrbitFieldLinearOps(const OrbitFieldLinearOps &) = delete;
    OrbitFieldLinearOps &operator=(const OrbitFieldLinearOps &) = delete;
    OrbitFieldLinearOps(OrbitFieldLinearOps &&) noexcept;
    OrbitFieldLinearOps &operator=(OrbitFieldLinearOps &&) noexcept;

    bool prepare_base(
        Context &context,
        bool periodic_cell,
        const std::vector<double> &nodal_ms_mass,
        const std::vector<std::size_t> &magnetic_nodes,
        const std::vector<std::size_t> &orbit_nodes,
        const std::vector<std::size_t> &spin_index_by_node,
        std::string &error);

    bool prepare_periodic_bloch(
        Context &context,
        const std::vector<std::size_t> &spin_index_by_node,
        const double q_xyz_rad_per_m[3],
        std::string &error);

    void add_base_field(const double *m, std::size_t phases, double *h);
    void add_base_jvp(
        const double *m, const double *dm, std::size_t phases,
        std::size_t directions, double *dh);
    void add_periodic_bloch_jvp(
        const Complex64 *dm, std::size_t phases, std::size_t directions,
        Complex64 *dh);

    bool periodic_q_matches(const double q_xyz_rad_per_m[3]) const noexcept;
    bool has_periodic_exchange() const noexcept;
    bool has_base_demag() const noexcept;
    bool has_periodic_demag() const noexcept;
    std::uint64_t poisson_rhs_count() const noexcept;
    double poisson_max_relative_residual() const noexcept;
    std::uint32_t poisson_solver_mask() const noexcept;

private:
    struct Impl;
    std::unique_ptr<Impl> impl_;
};

} // namespace fullmag::fem::nonlinear::gpu
