#pragma once

#include <cstddef>
#include <string>
#include <vector>

namespace fullmag::fem {
struct Context;
}

namespace fullmag::fem::nonlinear::gpu {

struct Workspace;
struct OrbitFieldView;

// A portable interleaved FP64 complex value. CUDA device kernels use this
// layout for signed periodic-cell Bloch vectors without std::complex ABI.
struct Complex64 {
    double real;
    double imag;
};

// Device-backed field and torque realization shared by HBM and Floquet.
// All sample arrays use compact magnetic-spin AoS layout. Context retains
// ownership of mesh and runtime operators. Workspace owns temporary and
// solver storage whose lifetime must cover both HBM and Hill.
class OrbitField final {
public:
    OrbitField(Context &context, Workspace &workspace);
    ~OrbitField();

    OrbitField(const OrbitField &) = delete;
    OrbitField &operator=(const OrbitField &) = delete;
    OrbitField(OrbitField &&) noexcept;
    OrbitField &operator=(OrbitField &&) noexcept;

    // Preparation validates the requested nonlinear stage and binds the
    // matching MFEM GPU operators. Unsupported terms fail closed.
    bool prepare(std::string &error);
    bool prepare_driven(std::string &error);
    bool prepare_autonomous(std::string &error);
    bool prepare_periodic_cell_bloch(const double q_xyz_rad_per_m[3], std::string &error);

    std::size_t spin_count() const noexcept;
    const std::vector<std::size_t> &magnetic_nodes() const noexcept;
    const std::vector<std::size_t> &orbit_nodes() const noexcept;
    const std::vector<std::size_t> &orbit_spin_index_by_node() const noexcept;
    const std::vector<double> &spin_weights_j_s() const noexcept;
    const std::vector<double> &alpha_by_spin() const noexcept;
    const std::vector<double> &reference_m_xyz() const noexcept;
    bool has_periodic_cell() const noexcept;
    bool uses_periodic_bloch_demag() const noexcept;
    bool periodic_cell_q_matches(const double q_xyz_rad_per_m[3]) const noexcept;
    std::uint64_t poisson_rhs_count() const noexcept;
    double poisson_max_relative_residual() const noexcept;
    std::uint32_t poisson_solver_mask() const noexcept;
    double autonomous_reference_current_a_per_m2() const noexcept;
    const double *spin_weights_j_s_device() const noexcept;
    const double *reference_m_xyz_device() const noexcept;
    OrbitFieldView device_view() const noexcept;
    Workspace &workspace();

    // Inputs and outputs are resident on the selected GPU. m/h/tau layout is
    // [phase][orbit_spin][xyz]. The phase grid is uniform on [0, 2*pi).
    // tau and dtau may be null for 2A/2B. current is held fixed for JVP.
    void evaluate_batch(
        const double *m,
        std::size_t phases,
        double *h,
        double *tau,
        double current_density_a_per_m2);

    // dm/dh/dtau layout is [phase][direction][orbit_spin][xyz].
    void evaluate_jvp_batch(
        const double *m,
        const double *dm,
        std::size_t phases,
        std::size_t directions,
        double *dh,
        double *dtau,
        double current_density_a_per_m2);

    // Signed spatial Bloch JVP for periodic 2B. Q is fixed at preparation,
    // and the same Q applies to every temporal harmonic. Complex arrays use
    // [phase][direction][orbit_spin][xyz] Complex64 values.
    void evaluate_periodic_cell_bloch_jvp_batch(
        const double *base_m,
        const Complex64 *delta_m,
        std::size_t phases,
        std::size_t directions,
        Complex64 *delta_h);

private:
    struct Impl;
    Impl *impl_ = nullptr;
};

} // namespace fullmag::fem::nonlinear::gpu
