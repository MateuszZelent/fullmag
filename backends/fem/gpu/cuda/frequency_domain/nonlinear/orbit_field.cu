#include "gpu/cuda/frequency_domain/nonlinear/orbit_field.cuh"
#include "gpu/cuda/frequency_domain/nonlinear/workspace.cuh"

#include <cmath>
#include <cstdint>

namespace fullmag::fem::nonlinear::gpu {
namespace {
constexpr double kMu0 = 1.2566370614359172953850573533118e-6;
constexpr unsigned kBlockSize = 128u;

__device__ __forceinline__ double nodal_or_uniform(
    const double *values, std::uint64_t node, double fallback)
{
    return values != nullptr ? values[node] : fallback;
}

__device__ __forceinline__ double magnetization_component(
    const OrbitFieldView &view,
    const double *compact_m,
    std::uint64_t phase,
    std::uint64_t spin_count,
    std::uint32_t node,
    unsigned component)
{
    const std::uint32_t spin = view.node_to_spin[node];
    if (spin != UINT32_MAX) {
        return compact_m[(phase * spin_count + spin) * 3u + component];
    }
    return view.reference_full_m_xyz[3u * node + component];
}

__device__ __forceinline__ double perturbation_component(
    const OrbitFieldView &view,
    const double *compact_dm,
    std::uint64_t phase,
    std::uint64_t direction,
    std::uint64_t spin_count,
    std::uint64_t direction_count,
    std::uint32_t node,
    unsigned component)
{
    const std::uint32_t spin = view.node_to_spin[node];
    if (spin == UINT32_MAX) {
        return 0.0;
    }
    const std::uint64_t index =
        ((phase * direction_count + direction) * spin_count + spin) * 3u + component;
    return compact_dm[index];
}

__device__ void add_local_field(
    const OrbitFieldView &view,
    std::uint32_t node,
    const double m[3],
    double h[3])
{
    const double ms = nodal_or_uniform(
        view.saturation_magnetisation, node, view.uniform_ms_a_per_m);
    if (!(ms > 0.0)) return;

    if ((view.flags & orbit_field_uniaxial) != 0u) {
        const double ku = nodal_or_uniform(view.uniaxial_ku, node, view.uniform_ku_j_per_m3);
        const double ku2 = nodal_or_uniform(view.uniaxial_ku2, node, view.uniform_ku2_j_per_m3);
        const double ux = view.uniaxial_axis_x != nullptr ? view.uniaxial_axis_x[node] : view.uniaxial_axis[0];
        const double uy = view.uniaxial_axis_y != nullptr ? view.uniaxial_axis_y[node] : view.uniaxial_axis[1];
        const double uz = view.uniaxial_axis_z != nullptr ? view.uniaxial_axis_z[node] : view.uniaxial_axis[2];
        const double projection = m[0] * ux + m[1] * uy + m[2] * uz;
        const double scale = (2.0 * ku * projection + 4.0 * ku2 * projection * projection * projection) /
            (kMu0 * ms);
        h[0] += scale * ux;
        h[1] += scale * uy;
        h[2] += scale * uz;
    }

    if ((view.flags & orbit_field_cubic) != 0u) {
        const double kc1 = nodal_or_uniform(view.cubic_kc1, node, view.uniform_kc1_j_per_m3);
        const double kc2 = nodal_or_uniform(view.cubic_kc2, node, view.uniform_kc2_j_per_m3);
        const double kc3 = nodal_or_uniform(view.cubic_kc3, node, view.uniform_kc3_j_per_m3);
        const double *a1 = view.cubic_axis1;
        const double *a2 = view.cubic_axis2;
        const double a3[3] = {
            a1[1] * a2[2] - a1[2] * a2[1],
            a1[2] * a2[0] - a1[0] * a2[2],
            a1[0] * a2[1] - a1[1] * a2[0],
        };
        const double mc[3] = {
            m[0] * a1[0] + m[1] * a1[1] + m[2] * a1[2],
            m[0] * a2[0] + m[1] * a2[1] + m[2] * a2[2],
            m[0] * a3[0] + m[1] * a3[1] + m[2] * a3[2],
        };
        const double m2[3] = {mc[0] * mc[0], mc[1] * mc[1], mc[2] * mc[2]};
        const double sigma = m2[0] * m2[1] + m2[1] * m2[2] + m2[0] * m2[2];
        const double prefactors[3] = {
            -2.0 * kc1 / (kMu0 * ms),
            -2.0 * kc2 / (kMu0 * ms),
            -4.0 * kc3 / (kMu0 * ms),
        };
        double hc[3] = {0.0, 0.0, 0.0};
        for (unsigned r = 0; r < 3u; ++r) {
            const unsigned a = (r + 1u) % 3u;
            const unsigned b = (r + 2u) % 3u;
            const double transverse = m2[a] + m2[b];
            hc[r] = prefactors[0] * mc[r] * transverse +
                    prefactors[1] * mc[r] * m2[a] * m2[b] +
                    prefactors[2] * sigma * mc[r] * transverse;
        }
        for (unsigned c = 0; c < 3u; ++c) {
            h[c] += hc[0] * a1[c] + hc[1] * a2[c] + hc[2] * a3[c];
        }
    }
}

__device__ void add_local_jvp(
    const OrbitFieldView &view,
    std::uint32_t node,
    const double m[3],
    const double dm[3],
    double dh[3])
{
    const double ms = nodal_or_uniform(
        view.saturation_magnetisation, node, view.uniform_ms_a_per_m);
    if (!(ms > 0.0)) return;

    if ((view.flags & orbit_field_uniaxial) != 0u) {
        const double ku = nodal_or_uniform(view.uniaxial_ku, node, view.uniform_ku_j_per_m3);
        const double ku2 = nodal_or_uniform(view.uniaxial_ku2, node, view.uniform_ku2_j_per_m3);
        const double u[3] = {
            view.uniaxial_axis_x != nullptr ? view.uniaxial_axis_x[node] : view.uniaxial_axis[0],
            view.uniaxial_axis_y != nullptr ? view.uniaxial_axis_y[node] : view.uniaxial_axis[1],
            view.uniaxial_axis_z != nullptr ? view.uniaxial_axis_z[node] : view.uniaxial_axis[2],
        };
        const double projection = m[0] * u[0] + m[1] * u[1] + m[2] * u[2];
        const double dprojection = dm[0] * u[0] + dm[1] * u[1] + dm[2] * u[2];
        const double scale = (2.0 * ku + 12.0 * ku2 * projection * projection) *
            dprojection / (kMu0 * ms);
        for (unsigned c = 0; c < 3u; ++c) dh[c] += scale * u[c];
    }

    if ((view.flags & orbit_field_cubic) != 0u) {
        const double kc1 = nodal_or_uniform(view.cubic_kc1, node, view.uniform_kc1_j_per_m3);
        const double kc2 = nodal_or_uniform(view.cubic_kc2, node, view.uniform_kc2_j_per_m3);
        const double kc3 = nodal_or_uniform(view.cubic_kc3, node, view.uniform_kc3_j_per_m3);
        const double *a1 = view.cubic_axis1;
        const double *a2 = view.cubic_axis2;
        const double a3[3] = {
            a1[1] * a2[2] - a1[2] * a2[1],
            a1[2] * a2[0] - a1[0] * a2[2],
            a1[0] * a2[1] - a1[1] * a2[0],
        };
        const double mc[3] = {
            m[0] * a1[0] + m[1] * a1[1] + m[2] * a1[2],
            m[0] * a2[0] + m[1] * a2[1] + m[2] * a2[2],
            m[0] * a3[0] + m[1] * a3[1] + m[2] * a3[2],
        };
        const double dmc[3] = {
            dm[0] * a1[0] + dm[1] * a1[1] + dm[2] * a1[2],
            dm[0] * a2[0] + dm[1] * a2[1] + dm[2] * a2[2],
            dm[0] * a3[0] + dm[1] * a3[1] + dm[2] * a3[2],
        };
        const double m2[3] = {mc[0] * mc[0], mc[1] * mc[1], mc[2] * mc[2]};
        const double sigma = m2[0] * m2[1] + m2[1] * m2[2] + m2[0] * m2[2];
        const double dsigma[3] = {
            2.0 * mc[0] * (m2[1] + m2[2]) * dmc[0] +
                2.0 * mc[1] * (m2[0] + m2[2]) * dmc[1] +
                2.0 * mc[2] * (m2[0] + m2[1]) * dmc[2],
        };
        const double prefactors[3] = {
            -2.0 * kc1 / (kMu0 * ms),
            -2.0 * kc2 / (kMu0 * ms),
            -4.0 * kc3 / (kMu0 * ms),
        };
        double dhc[3] = {0.0, 0.0, 0.0};
        for (unsigned r = 0; r < 3u; ++r) {
            const unsigned a = (r + 1u) % 3u;
            const unsigned b = (r + 2u) % 3u;
            const double t = m2[a] + m2[b];
            const double dt = 2.0 * mc[a] * dmc[a] + 2.0 * mc[b] * dmc[b];
            dhc[r] += prefactors[0] * (dmc[r] * t + mc[r] * dt);
            dhc[r] += prefactors[1] * (dmc[r] * m2[a] * m2[b] +
                mc[r] * (2.0 * mc[a] * dmc[a] * m2[b] + m2[a] * 2.0 * mc[b] * dmc[b]));
            dhc[r] += prefactors[2] * (dsigma[0] * mc[r] * t + sigma * dmc[r] * t +
                sigma * mc[r] * dt);
        }
        for (unsigned c = 0; c < 3u; ++c) {
            dh[c] += dhc[0] * a1[c] + dhc[1] * a2[c] + dhc[2] * a3[c];
        }
    }
}

__device__ void evaluate_spin_field(
    const OrbitFieldView &view,
    const double *m,
    std::uint64_t phase,
    std::uint64_t phases,
    std::uint64_t spin,
    double *h_xyz)
{
    const std::uint64_t n = view.spin_count;
    const std::uint32_t node = view.spin_to_node[spin];
    const double local_m[3] = {
        m[(phase * n + spin) * 3u + 0u],
        m[(phase * n + spin) * 3u + 1u],
        m[(phase * n + spin) * 3u + 2u],
    };
    double out[3] = {
        view.static_h_x != nullptr ? view.static_h_x[node] : view.external_h_xyz_a_per_m[0],
        view.static_h_y != nullptr ? view.static_h_y[node] : view.external_h_xyz_a_per_m[1],
        view.static_h_z != nullptr ? view.static_h_z[node] : view.external_h_xyz_a_per_m[2],
    };
    if ((view.flags & orbit_field_exchange) != 0u) {
        const double inverse_ms_mass = view.inverse_exchange_ms_mass[node];
        double km[3] = {0.0, 0.0, 0.0};
        const std::uint32_t begin = view.exchange.row_offsets[node];
        const std::uint32_t end = view.exchange.row_offsets[node + 1u];
        for (std::uint32_t cursor = begin; cursor < end; ++cursor) {
            const std::uint32_t col = view.exchange.column_indices[cursor];
            if (col == node) continue;
            const double weight = view.exchange.values[cursor];
            for (unsigned c = 0; c < 3u; ++c) {
                const double value = magnetization_component(view, m, phase, n, col, c);
                const double row_value = view.node_to_spin[node] != UINT32_MAX
                    ? local_m[c] : view.reference_full_m_xyz[3u * node + c];
                km[c] = fma(weight, value - row_value, km[c]);
            }
        }
        if (inverse_ms_mass > 0.0) {
            const double scale = -(2.0 / kMu0) * inverse_ms_mass;
            out[0] += scale * km[0];
            out[1] += scale * km[1];
            out[2] += scale * km[2];
        }
    }
    add_local_field(view, node, local_m, out);
    h_xyz[0] = out[0];
    h_xyz[1] = out[1];
    h_xyz[2] = out[2];
    (void)phases;
}

__device__ void evaluate_spin_jvp(
    const OrbitFieldView &view,
    const double *m,
    const double *dm,
    std::uint64_t phase,
    std::uint64_t phases,
    std::uint64_t direction,
    std::uint64_t directions,
    std::uint64_t spin,
    double *dh_xyz)
{
    const std::uint64_t n = view.spin_count;
    const std::uint32_t node = view.spin_to_node[spin];
    const std::uint64_t mbase = (phase * n + spin) * 3u;
    const std::uint64_t dbase = ((phase * directions + direction) * n + spin) * 3u;
    const double local_m[3] = {m[mbase], m[mbase + 1u], m[mbase + 2u]};
    const double local_dm[3] = {dm[dbase], dm[dbase + 1u], dm[dbase + 2u]};
    double out[3] = {0.0, 0.0, 0.0};
    if ((view.flags & orbit_field_exchange) != 0u) {
        const double inverse_ms_mass = view.inverse_exchange_ms_mass[node];
        double km[3] = {0.0, 0.0, 0.0};
        const std::uint32_t begin = view.exchange.row_offsets[node];
        const std::uint32_t end = view.exchange.row_offsets[node + 1u];
        for (std::uint32_t cursor = begin; cursor < end; ++cursor) {
            const std::uint32_t col = view.exchange.column_indices[cursor];
            if (col == node) continue;
            const double weight = view.exchange.values[cursor];
            for (unsigned c = 0; c < 3u; ++c) {
                const double value = perturbation_component(view, dm, phase, direction, n, directions, col, c);
                const double row_value = local_dm[c];
                km[c] = fma(weight, value - row_value, km[c]);
            }
        }
        if (inverse_ms_mass > 0.0) {
            const double scale = -(2.0 / kMu0) * inverse_ms_mass;
            out[0] += scale * km[0];
            out[1] += scale * km[1];
            out[2] += scale * km[2];
        }
    }
    add_local_jvp(view, node, local_m, local_dm, out);
    dh_xyz[0] = out[0];
    dh_xyz[1] = out[1];
    dh_xyz[2] = out[2];
    (void)phases;
}

__global__ void evaluate_batch_kernel(
    OrbitFieldView view,
    const double *m,
    std::uint64_t phases,
    double *h,
    double *tau,
    double current,
    unsigned long long *counter)
{
    mark_kernel(counter);
    const std::uint64_t total = phases * view.spin_count;
    const std::uint64_t stride = static_cast<std::uint64_t>(gridDim.x) * blockDim.x;
    for (std::uint64_t linear = static_cast<std::uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
         linear < total; linear += stride) {
        const std::uint64_t phase = linear / view.spin_count;
        const std::uint64_t spin = linear % view.spin_count;
        evaluate_spin_field(view, m, phase, phases, spin, h + 3u * linear);
        if (tau != nullptr) {
            evaluate_orbit_torque_spin(view, m, phase, phases, spin, current, tau + 3u * linear);
        }
    }
}

__global__ void evaluate_jvp_batch_kernel(
    OrbitFieldView view,
    const double *m,
    const double *dm,
    std::uint64_t phases,
    std::uint64_t directions,
    double *dh,
    double *dtau,
    double current,
    unsigned long long *counter)
{
    mark_kernel(counter);
    const std::uint64_t total = phases * directions * view.spin_count;
    const std::uint64_t stride = static_cast<std::uint64_t>(gridDim.x) * blockDim.x;
    for (std::uint64_t linear = static_cast<std::uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
         linear < total; linear += stride) {
        const std::uint64_t spin = linear % view.spin_count;
        const std::uint64_t direction = (linear / view.spin_count) % directions;
        const std::uint64_t phase = linear / (view.spin_count * directions);
        evaluate_spin_jvp(view, m, dm, phase, phases, direction, directions, spin, dh + 3u * linear);
        if (dtau != nullptr) {
            evaluate_orbit_torque_jvp_spin(
                view, m, dm, phase, phases, direction, directions, spin, current, dtau + 3u * linear);
        }
    }
}

__device__ __forceinline__ void torque_cross(const double *a, const double *b, double *out)
{
    out[0] = a[1] * b[2] - a[2] * b[1];
    out[1] = a[2] * b[0] - a[0] * b[2];
    out[2] = a[0] * b[1] - a[1] * b[0];
}

// Gilbert-converted torque in the same basis for the value and its JVP.
// Only the CPP efficiency depends on m. The current is fixed in the JVP.
template <bool Derivative>
__device__ __forceinline__ void evaluate_current_torque(
    const OrbitFieldView &view, std::uint64_t spin, const double *m, const double *dm,
    double current, double *out)
{
    out[0] = out[1] = out[2] = 0.0;
    if ((view.flags & orbit_field_dc_torque) == 0u) return;
    const auto node = view.spin_to_node[spin];
    if ((view.magnetic_node_mask && !view.magnetic_node_mask[node]) ||
        (view.current_active_node_mask && !view.current_active_node_mask[node])) return;

    const double ms = nodal_or_uniform(view.saturation_magnetisation, node, view.uniform_ms_a_per_m);
    const double alpha = nodal_or_uniform(view.gilbert_damping, node, view.uniform_alpha);
    if (!(ms > 0.0)) return;
    const double *axis = view.torque_axis_xyz;
    double single[3], twice[3];
    torque_cross(m, axis, single);
    torque_cross(m, single, twice);

    constexpr double hbar = 1.054571817e-34;
    constexpr double electron_charge = 1.602176634e-19;
    const double inv_gilbert = 1.0 / (1.0 + alpha * alpha);
    double dl, fl;
    double d_dl = 0.0, d_fl = 0.0;
    if ((view.flags & orbit_field_cpp_torque) != 0u) {
        const double lambda_sq = view.cpp_lambda * view.cpp_lambda;
        const double projection = m[0] * axis[0] + m[1] * axis[1] + m[2] * axis[2];
        const double denominator = lambda_sq + 1.0 + (lambda_sq - 1.0) * projection;
        const double efficiency = view.cpp_degree * lambda_sq / denominator;
        const double prefactor = current * hbar * view.gamma0_m_per_a_s /
            (electron_charge * kMu0 * ms * view.cpp_thickness_m);
        dl = prefactor * (efficiency + alpha * view.cpp_epsilon_prime) * inv_gilbert;
        fl = prefactor * (view.cpp_epsilon_prime - alpha * efficiency) * inv_gilbert;
        if constexpr (Derivative) {
            const double dprojection = dm[0] * axis[0] + dm[1] * axis[1] + dm[2] * axis[2];
            const double d_efficiency = -efficiency * (lambda_sq - 1.0) * dprojection / denominator;
            d_dl = prefactor * d_efficiency * inv_gilbert;
            d_fl = -alpha * d_dl;
        }
    } else if ((view.flags & orbit_field_sot_torque) != 0u) {
        const double omega_base = (view.gamma0_m_per_a_s / kMu0) * hbar * current /
            (2.0 * electron_charge * ms * view.sot_thickness_m);
        const double omega_dl = omega_base * view.sot_xi_dl;
        const double omega_fl = omega_base * view.sot_xi_fl;
        dl = -(omega_dl - alpha * omega_fl) * inv_gilbert;
        fl = (omega_fl + alpha * omega_dl) * inv_gilbert;
    } else {
        return;
    }
    if constexpr (Derivative) {
        double d_single[3], left[3], right[3];
        torque_cross(dm, axis, d_single);
        torque_cross(dm, single, left);
        torque_cross(m, d_single, right);
        for (unsigned c = 0; c < 3u; ++c) {
            out[c] = d_dl * twice[c] + dl * (left[c] + right[c]) +
                     d_fl * single[c] + fl * d_single[c];
        }
    } else {
        for (unsigned c = 0; c < 3u; ++c) out[c] = dl * twice[c] + fl * single[c];
    }
}

} // namespace

__device__ void evaluate_orbit_field_spin(
    const OrbitFieldView &view,
    const double *m_aos,
    std::uint64_t phase,
    std::uint64_t phase_count,
    std::uint64_t spin,
    double *h_xyz)
{
    evaluate_spin_field(view, m_aos, phase, phase_count, spin, h_xyz);
}

__device__ void evaluate_orbit_torque_spin(
    const OrbitFieldView &view,
    const double *m_aos,
    std::uint64_t phase,
    std::uint64_t,
    std::uint64_t spin,
    double current_density_a_per_m2,
    double *tau_xyz)
{
    const double *m = m_aos + 3u * (phase * view.spin_count + spin);
    evaluate_current_torque<false>(view, spin, m, nullptr, current_density_a_per_m2, tau_xyz);
}

__device__ void evaluate_orbit_field_jvp_spin(
    const OrbitFieldView &view,
    const double *m_aos,
    const double *dm_aos,
    std::uint64_t phase,
    std::uint64_t phase_count,
    std::uint64_t direction,
    std::uint64_t direction_count,
    std::uint64_t spin,
    double *dh_xyz)
{
    evaluate_spin_jvp(view, m_aos, dm_aos, phase, phase_count,
                      direction, direction_count, spin, dh_xyz);
}

__device__ void evaluate_orbit_torque_jvp_spin(
    const OrbitFieldView &view,
    const double *m_aos,
    const double *dm_aos,
    std::uint64_t phase,
    std::uint64_t,
    std::uint64_t direction,
    std::uint64_t directions,
    std::uint64_t spin,
    double current_density_a_per_m2,
    double *dtau_xyz)
{
    const double *m = m_aos + 3u * (phase * view.spin_count + spin);
    const double *dm = dm_aos + 3u * ((phase * directions + direction) * view.spin_count + spin);
    evaluate_current_torque<true>(view, spin, m, dm, current_density_a_per_m2, dtau_xyz);
}

void orbit_field_launch_batch(
    const OrbitFieldView &view,
    const double *m,
    std::size_t phases,
    double *h,
    double *tau,
    double current_density_a_per_m2,
    Workspace &workspace)
{
    const auto count = checked_product(phases, static_cast<std::size_t>(view.spin_count));
    const auto blocks = static_cast<unsigned>(std::min<std::size_t>(
        (count + kBlockSize - 1u) / kBlockSize, 65535u));
    evaluate_batch_kernel<<<blocks, kBlockSize, 0, workspace.stream()>>>(
        view, m, phases, h, tau, current_density_a_per_m2, workspace.counter());
    workspace.launched("orbit-field batch");
}

void orbit_field_launch_jvp_batch(
    const OrbitFieldView &view,
    const double *m,
    const double *dm,
    std::size_t phases,
    std::size_t directions,
    double *dh,
    double *dtau,
    double current_density_a_per_m2,
    Workspace &workspace)
{
    const auto count = checked_product(
        checked_product(phases, directions), static_cast<std::size_t>(view.spin_count));
    const auto blocks = static_cast<unsigned>(std::min<std::size_t>(
        (count + kBlockSize - 1u) / kBlockSize, 65535u));
    evaluate_jvp_batch_kernel<<<blocks, kBlockSize, 0, workspace.stream()>>>(
        view, m, dm, phases, directions, dh, dtau, current_density_a_per_m2, workspace.counter());
    workspace.launched("orbit-field JVP batch");
}

} // namespace fullmag::fem::nonlinear::gpu
