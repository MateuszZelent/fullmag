#pragma once

#include "gpu/frequency_domain/nonlinear/orbit_field.hpp"

#include <cstddef>
#include <cstdint>
#include <type_traits>

namespace fullmag::fem::nonlinear::gpu {

struct DeviceCsrView {
    std::uint64_t rows;
    std::uint64_t nnz;
    const std::uint32_t *row_offsets;
    const std::uint32_t *column_indices;
    const double *values;
};

// Non-owning trivially-copyable view of immutable FEM inputs and reusable
// device operators. The owning OrbitField/Workspace must outlive every launch
// that consumes this value.
struct OrbitFieldView {
    std::uint64_t full_node_count;
    std::uint64_t spin_count;
    const std::uint32_t *spin_to_node;
    const std::uint32_t *node_to_spin;
    const std::uint8_t *magnetic_node_mask;

    DeviceCsrView exchange;
    const double *inverse_exchange_ms_mass;
    const double *saturation_magnetisation;
    const double *gilbert_damping;
    const double *spin_weights_j_s;
    const double *reference_m_xyz;
    const double *reference_full_m_xyz;
    const std::uint8_t *current_active_node_mask;

    const double *uniaxial_ku;
    const double *uniaxial_ku2;
    const double *uniaxial_axis_x;
    const double *uniaxial_axis_y;
    const double *uniaxial_axis_z;
    const double *cubic_kc1;
    const double *cubic_kc2;
    const double *cubic_kc3;
    const double *static_h_x;
    const double *static_h_y;
    const double *static_h_z;
    double uniaxial_axis[3];
    double cubic_axis1[3];
    double cubic_axis2[3];
    // Shared spin axis: CPP spin polarization or SOT sigma.
    double torque_axis_xyz[3];
    double cpp_lambda;
    double cpp_degree;
    double cpp_epsilon_prime;
    double cpp_thickness_m;
    double sot_xi_dl;
    double sot_xi_fl;
    double sot_thickness_m;

    double gamma0_m_per_a_s;
    double uniform_ms_a_per_m;
    double uniform_alpha;
    double uniform_ku_j_per_m3;
    double uniform_ku2_j_per_m3;
    double uniform_kc1_j_per_m3;
    double uniform_kc2_j_per_m3;
    double uniform_kc3_j_per_m3;
    double external_h_xyz_a_per_m[3];
    std::uint32_t flags;
    std::uint32_t reserved;
};

struct PeriodicCellBlochView {
    std::uint64_t spin_count;
    std::uint64_t exchange_rows;
    std::uint64_t exchange_nnz;
    DeviceCsrView exchange_real;
    DeviceCsrView exchange_imag;
    DeviceCsrView magnetic_mass_real;
    DeviceCsrView magnetic_mass_imag;
    DeviceCsrView poisson_stiffness_real;
    DeviceCsrView poisson_stiffness_imag;
    DeviceCsrView poisson_rhs_real;
    DeviceCsrView poisson_rhs_imag;
    DeviceCsrView field_recovery_real;
    DeviceCsrView field_recovery_imag;
    std::uint64_t p2_potential_dof_count;
    const std::uint32_t *periodic_spin_representatives;
    const std::uint32_t *periodic_p2_representatives;
    const std::uint32_t *poisson_dirichlet_dofs;
    const double *ms;
    const double *spin_weights_j_s;
    double q_xyz_rad_per_m[3];
    std::uint32_t flags;
    std::uint32_t reserved;
};

enum OrbitFieldFlags : std::uint32_t {
    orbit_field_exchange = 1u << 0,
    orbit_field_uniaxial = 1u << 1,
    orbit_field_cubic = 1u << 2,
    orbit_field_demag = 1u << 3,
    orbit_field_rf_drive = 1u << 4,
    orbit_field_dc_torque = 1u << 5,
    orbit_field_periodic_cell = 1u << 6,
    orbit_field_periodic_demag = 1u << 7,
    orbit_field_cpp_torque = 1u << 8,
    orbit_field_sot_torque = 1u << 9,
};

static_assert(std::is_standard_layout_v<Complex64> && std::is_trivially_copyable_v<Complex64>);
static_assert(std::is_standard_layout_v<DeviceCsrView> && std::is_trivially_copyable_v<DeviceCsrView>);
static_assert(std::is_standard_layout_v<OrbitFieldView> && std::is_trivially_copyable_v<OrbitFieldView>);
static_assert(std::is_standard_layout_v<PeriodicCellBlochView> && std::is_trivially_copyable_v<PeriodicCellBlochView>);

void orbit_field_launch_batch(
    const OrbitFieldView &view,
    const double *m,
    std::size_t phases,
    double *h,
    double *tau,
    double current_density_a_per_m2,
    Workspace &workspace);

void orbit_field_launch_jvp_batch(
    const OrbitFieldView &view,
    const double *m,
    const double *dm,
    std::size_t phases,
    std::size_t directions,
    double *dh,
    double *dtau,
    double current_density_a_per_m2,
    Workspace &workspace);

#if defined(__CUDACC__)
__device__ void evaluate_orbit_field_spin(
    const OrbitFieldView &view,
    const double *m_aos,
    std::uint64_t phase,
    std::uint64_t phase_count,
    std::uint64_t spin,
    double *h_xyz);

__device__ void evaluate_orbit_torque_spin(
    const OrbitFieldView &view,
    const double *m_aos,
    std::uint64_t phase,
    std::uint64_t phase_count,
    std::uint64_t spin,
    double current_density_a_per_m2,
    double *tau_s_inv_xyz);

__device__ void evaluate_orbit_field_jvp_spin(
    const OrbitFieldView &view,
    const double *m_aos,
    const double *dm_aos,
    std::uint64_t phase,
    std::uint64_t phase_count,
    std::uint64_t direction,
    std::uint64_t direction_count,
    std::uint64_t spin,
    double *dh_xyz);

__device__ void evaluate_orbit_torque_jvp_spin(
    const OrbitFieldView &view,
    const double *m_aos,
    const double *dm_aos,
    std::uint64_t phase,
    std::uint64_t phase_count,
    std::uint64_t direction,
    std::uint64_t direction_count,
    std::uint64_t spin,
    double current_density_a_per_m2,
    double *dtau_s_inv_xyz);
#endif

} // namespace fullmag::fem::nonlinear::gpu
