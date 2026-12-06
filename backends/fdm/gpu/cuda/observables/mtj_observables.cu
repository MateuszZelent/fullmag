/*
 * mtj_observables.cu - Device-resident FP64 reductions for MTJ electrical,
 * spin-diode lock-in, online polarity-agnostic vortex core state, and
 * moving-aperture core-local energy (`docs/physics/1040` §2.1-2.3).
 *
 * Strictly zero warm-step full-vector H2D/D2H transfers: all reductions run
 * on device and read back only bounded 128 B electrical and/or 80 B vortex
 * scalar structs through pre-allocated pinned host bounce buffers.
 */

#include "mtj_observables.cuh"

#include <cuda_runtime.h>
#include <algorithm>
#include <cmath>
#include <cstdint>
#include <new>
#include <type_traits>

namespace fullmag {
namespace fdm {

extern void set_cuda_error(Context &ctx, const char *operation, cudaError_t err);

namespace {

constexpr uint32_t kObsBlockSize = 256u;
constexpr uint32_t kObsMaxBlocks = 256u;
constexpr double kMu0 = 4.0 * 3.141592653589793238462643383279502884 * 1.0e-7;

struct Vec3d {
    double x;
    double y;
    double z;
};

struct VortexPass1Partial {
    double peak_abs_mz;
    double peak_mz;
    uint64_t peak_idx;
    double sum_w_pos;
    double sum_wx_pos;
    double sum_wy_pos;
    double sum_w_neg;
    double sum_wx_neg;
    double sum_wy_neg;
};

struct VortexPass1Summary {
    double peak_abs_mz;
    double x_c;
    double y_c;
    double total_w;
    int32_t polarity;
    int32_t expelled;
};

struct VortexPass2Partial {
    double sum_w_r2;
    double circ_num;
    double circ_den;
    double e_core_j;
};

struct VortexLayerDeviceParams {
    DeviceVectorField m;
    DeviceVectorField h_ex;
    DeviceVectorField h_demag;
    DeviceVectorField h_dmi;
    DeviceVectorField h_rotated_dmi;
    const uint8_t *active_mask;
    uint64_t cell_count;
    uint32_t nx;
    uint32_t ny;
    double dx;
    double dy;
    double dz;
    double ms;
    int has_uniaxial_anisotropy;
    double Ku1;
    double Ku2;
    int has_cubic_anisotropy;
    double Kc1;
    double Kc2;
    double Kc3;
    int has_rotated_interfacial_dmi;
    const double *ms_field;
    const double *ku1_field;
    const double *ku2_field;
    const double *anis_ux;
    const double *anis_uy;
    const double *anis_uz;
};

static_assert(
    std::is_trivially_copyable<VortexLayerDeviceParams>::value,
    "VortexLayerDeviceParams must be trivially copyable for CUDA kernel launch");

__device__ __forceinline__ double device_quiet_nan() {
    return __longlong_as_double(0x7ff8000000000000LL);
}

__device__ __forceinline__ double dot_v3(Vec3d a, Vec3d b) {
    return a.x * b.x + a.y * b.y + a.z * b.z;
}

template <typename Scalar>
__device__ __forceinline__ Vec3d read_vec_f64(const DeviceVectorField &field, uint64_t idx) {
    const auto *fx = reinterpret_cast<const Scalar *>(field.x);
    const auto *fy = reinterpret_cast<const Scalar *>(field.y);
    const auto *fz = reinterpret_cast<const Scalar *>(field.z);
    return Vec3d{
        static_cast<double>(fx[idx]),
        static_cast<double>(fy[idx]),
        static_cast<double>(fz[idx]),
    };
}

__device__ __forceinline__ bool peak_is_better(
    double cand_abs,
    uint64_t cand_idx,
    double cur_abs,
    uint64_t cur_idx)
{
    return (cand_abs > cur_abs) || (cand_abs == cur_abs && cand_idx < cur_idx);
}

__host__ inline void normalize_axis_host(const double in[3], double out[3]) {
    const double n = std::sqrt(in[0] * in[0] + in[1] * in[1] + in[2] * in[2]);
    if (n > 0.0 && std::isfinite(n)) {
        out[0] = in[0] / n;
        out[1] = in[1] / n;
        out[2] = in[2] / n;
    } else {
        out[0] = 0.0;
        out[1] = 0.0;
        out[2] = 0.0;
    }
}

__global__ void mtj_electrical_observables_kernel(
    const fullmag_mtj_circuit_stage_state_v1 * __restrict__ d_stage,
    double r_series_ohm,
    double r_p_ref_ohm,
    double v_breakdown_v,
    double rf_power_w,
    double v_dc_baseline_v,
    fullmag_mtj_electrical_observables_v1 * __restrict__ d_out)
{
    if (blockIdx.x != 0 || threadIdx.x != 0) {
        return;
    }
    const fullmag_mtj_circuit_stage_state_v1 st = *d_stage;
    fullmag_mtj_electrical_observables_v1 obs{};
    obs.prefix.abi_version = FULLMAG_MTJ_ABI_V1;
    obs.prefix.struct_version = FULLMAG_MTJ_STRUCT_VERSION_V1;
    obs.prefix.struct_size =
        static_cast<uint32_t>(sizeof(fullmag_mtj_electrical_observables_v1));
    obs.prefix.reserved_flags = 0u;
    obs.prefix.required_features = FULLMAG_MTJ_FEAT_EXTERNAL_CIRCUIT_DAE;
    obs.prefix.reserved0 = 0u;

    obs.time_s = st.time_s;
    obs.mtj_resistance_ohm = st.r_mtj_ohm;
    obs.mtj_conductance_s = st.g_mtj_s;
    obs.mtj_voltage_v = st.v_mtj_v;
    obs.mtj_current_a = st.i_mtj_a;
    obs.mtj_tmr_ratio = (r_p_ref_ohm > 0.0)
        ? ((st.r_mtj_ohm - r_p_ref_ohm) / r_p_ref_ohm)
        : 0.0;
    obs.mtj_joule_power_w =
        st.v_c_pad_v * st.i_mtj_a + r_series_ohm * st.i_l_field_line_a * st.i_l_field_line_a;
    obs.mtj_breakdown_ratio = (v_breakdown_v > 0.0)
        ? (st.max_barrier_voltage_v / v_breakdown_v)
        : 0.0;

    if (st.lockin_weight_s > 0.0) {
        const double inv_w = 1.0 / st.lockin_weight_s;
        const double v_dc_mean = st.lockin_v_dc_acc * inv_w;
        const double v_rec = v_dc_mean - v_dc_baseline_v;
        obs.spin_diode_rectified_voltage_v = v_rec;
        obs.spin_diode_in_phase_v = 2.0 * st.lockin_in_phase_acc * inv_w;
        obs.spin_diode_quadrature_v = 2.0 * st.lockin_quad_acc * inv_w;
        obs.spin_diode_sensitivity_v_per_w = (rf_power_w > 0.0) ? (v_rec / rf_power_w) : 0.0;
    } else {
        obs.spin_diode_rectified_voltage_v = 0.0;
        obs.spin_diode_in_phase_v = 0.0;
        obs.spin_diode_quadrature_v = 0.0;
        obs.spin_diode_sensitivity_v_per_w = 0.0;
    }

    *d_out = obs;
}

template <typename Scalar>
__global__ void vortex_pass1_reduce_kernel(
    const Scalar * __restrict__ m_z,
    const uint8_t * __restrict__ active_mask,
    uint64_t cell_count,
    uint32_t nx,
    uint32_t ny,
    double dx,
    double dy,
    double origin_x_m,
    double origin_y_m,
    double weight_power,
    VortexPass1Partial * __restrict__ partials)
{
    __shared__ double sh_peak_abs[kObsBlockSize];
    __shared__ double sh_peak_mz[kObsBlockSize];
    __shared__ uint64_t sh_peak_idx[kObsBlockSize];
    __shared__ double sh_w_pos[kObsBlockSize];
    __shared__ double sh_wx_pos[kObsBlockSize];
    __shared__ double sh_wy_pos[kObsBlockSize];
    __shared__ double sh_w_neg[kObsBlockSize];
    __shared__ double sh_wx_neg[kObsBlockSize];
    __shared__ double sh_wy_neg[kObsBlockSize];

    double local_peak_abs = -1.0;
    double local_peak_mz = 0.0;
    uint64_t local_peak_idx = UINT64_MAX;
    double local_w_pos = 0.0;
    double local_wx_pos = 0.0;
    double local_wy_pos = 0.0;
    double local_w_neg = 0.0;
    double local_wx_neg = 0.0;
    double local_wy_neg = 0.0;

    const uint64_t xy_count = static_cast<uint64_t>(nx) * static_cast<uint64_t>(ny);
    const uint64_t stride = static_cast<uint64_t>(gridDim.x) * static_cast<uint64_t>(blockDim.x);
    for (uint64_t i = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
         i < cell_count;
         i += stride) {
        if (active_mask != nullptr && active_mask[i] == 0u) {
            continue;
        }
        const double mz = static_cast<double>(m_z[i]);
        const double abs_mz = fabs(mz);
        if (peak_is_better(abs_mz, i, local_peak_abs, local_peak_idx)) {
            local_peak_abs = abs_mz;
            local_peak_mz = mz;
            local_peak_idx = i;
        }
        const uint64_t xy = i % xy_count;
        const uint32_t iy = static_cast<uint32_t>(xy / nx);
        const uint32_t ix = static_cast<uint32_t>(xy - static_cast<uint64_t>(iy) * nx);
        const double x_m = origin_x_m + (static_cast<double>(ix) + 0.5) * dx;
        const double y_m = origin_y_m + (static_cast<double>(iy) + 0.5) * dy;
        if (mz > 0.0) {
            const double w = pow(mz, weight_power);
            local_w_pos += w;
            local_wx_pos += w * x_m;
            local_wy_pos += w * y_m;
        } else if (mz < 0.0) {
            const double w = pow(-mz, weight_power);
            local_w_neg += w;
            local_wx_neg += w * x_m;
            local_wy_neg += w * y_m;
        }
    }

    const uint32_t tid = threadIdx.x;
    sh_peak_abs[tid] = local_peak_abs;
    sh_peak_mz[tid] = local_peak_mz;
    sh_peak_idx[tid] = local_peak_idx;
    sh_w_pos[tid] = local_w_pos;
    sh_wx_pos[tid] = local_wx_pos;
    sh_wy_pos[tid] = local_wy_pos;
    sh_w_neg[tid] = local_w_neg;
    sh_wx_neg[tid] = local_wx_neg;
    sh_wy_neg[tid] = local_wy_neg;
    __syncthreads();

    for (uint32_t s = kObsBlockSize / 2u; s > 0u; s >>= 1u) {
        if (tid < s) {
            if (peak_is_better(
                    sh_peak_abs[tid + s],
                    sh_peak_idx[tid + s],
                    sh_peak_abs[tid],
                    sh_peak_idx[tid])) {
                sh_peak_abs[tid] = sh_peak_abs[tid + s];
                sh_peak_mz[tid] = sh_peak_mz[tid + s];
                sh_peak_idx[tid] = sh_peak_idx[tid + s];
            }
            sh_w_pos[tid] += sh_w_pos[tid + s];
            sh_wx_pos[tid] += sh_wx_pos[tid + s];
            sh_wy_pos[tid] += sh_wy_pos[tid + s];
            sh_w_neg[tid] += sh_w_neg[tid + s];
            sh_wx_neg[tid] += sh_wx_neg[tid + s];
            sh_wy_neg[tid] += sh_wy_neg[tid + s];
        }
        __syncthreads();
    }

    if (tid == 0u) {
        partials[blockIdx.x] = VortexPass1Partial{
            sh_peak_abs[0],
            sh_peak_mz[0],
            sh_peak_idx[0],
            sh_w_pos[0],
            sh_wx_pos[0],
            sh_wy_pos[0],
            sh_w_neg[0],
            sh_wx_neg[0],
            sh_wy_neg[0],
        };
    }
}

__global__ void vortex_pass1_finish_kernel(
    const VortexPass1Partial * __restrict__ partials,
    uint32_t block_count,
    double min_abs_mz,
    VortexPass1Summary * __restrict__ summary_out)
{
    __shared__ double sh_peak_abs[kObsBlockSize];
    __shared__ double sh_peak_mz[kObsBlockSize];
    __shared__ uint64_t sh_peak_idx[kObsBlockSize];
    __shared__ double sh_w_pos[kObsBlockSize];
    __shared__ double sh_wx_pos[kObsBlockSize];
    __shared__ double sh_wy_pos[kObsBlockSize];
    __shared__ double sh_w_neg[kObsBlockSize];
    __shared__ double sh_wx_neg[kObsBlockSize];
    __shared__ double sh_wy_neg[kObsBlockSize];

    double local_peak_abs = -1.0;
    double local_peak_mz = 0.0;
    uint64_t local_peak_idx = UINT64_MAX;
    double local_w_pos = 0.0;
    double local_wx_pos = 0.0;
    double local_wy_pos = 0.0;
    double local_w_neg = 0.0;
    double local_wx_neg = 0.0;
    double local_wy_neg = 0.0;

    for (uint32_t i = threadIdx.x; i < block_count; i += kObsBlockSize) {
        const VortexPass1Partial p = partials[i];
        if (peak_is_better(p.peak_abs_mz, p.peak_idx, local_peak_abs, local_peak_idx)) {
            local_peak_abs = p.peak_abs_mz;
            local_peak_mz = p.peak_mz;
            local_peak_idx = p.peak_idx;
        }
        local_w_pos += p.sum_w_pos;
        local_wx_pos += p.sum_wx_pos;
        local_wy_pos += p.sum_wy_pos;
        local_w_neg += p.sum_w_neg;
        local_wx_neg += p.sum_wx_neg;
        local_wy_neg += p.sum_wy_neg;
    }

    const uint32_t tid = threadIdx.x;
    sh_peak_abs[tid] = local_peak_abs;
    sh_peak_mz[tid] = local_peak_mz;
    sh_peak_idx[tid] = local_peak_idx;
    sh_w_pos[tid] = local_w_pos;
    sh_wx_pos[tid] = local_wx_pos;
    sh_wy_pos[tid] = local_wy_pos;
    sh_w_neg[tid] = local_w_neg;
    sh_wx_neg[tid] = local_wx_neg;
    sh_wy_neg[tid] = local_wy_neg;
    __syncthreads();

    for (uint32_t s = kObsBlockSize / 2u; s > 0u; s >>= 1u) {
        if (tid < s) {
            if (peak_is_better(
                    sh_peak_abs[tid + s],
                    sh_peak_idx[tid + s],
                    sh_peak_abs[tid],
                    sh_peak_idx[tid])) {
                sh_peak_abs[tid] = sh_peak_abs[tid + s];
                sh_peak_mz[tid] = sh_peak_mz[tid + s];
                sh_peak_idx[tid] = sh_peak_idx[tid + s];
            }
            sh_w_pos[tid] += sh_w_pos[tid + s];
            sh_wx_pos[tid] += sh_wx_pos[tid + s];
            sh_wy_pos[tid] += sh_wy_pos[tid + s];
            sh_w_neg[tid] += sh_w_neg[tid + s];
            sh_wx_neg[tid] += sh_wx_neg[tid + s];
            sh_wy_neg[tid] += sh_wy_neg[tid + s];
        }
        __syncthreads();
    }

    if (tid == 0u) {
        VortexPass1Summary s{};
        const double peak_abs = sh_peak_abs[0];
        const double peak_mz = sh_peak_mz[0];
        s.peak_abs_mz = (peak_abs > 0.0) ? peak_abs : 0.0;
        if (!isfinite(peak_abs) || peak_abs < min_abs_mz || peak_abs < 1.0e-30) {
            s.expelled = 1;
            s.polarity = 0;
            s.x_c = device_quiet_nan();
            s.y_c = device_quiet_nan();
            s.total_w = 0.0;
        } else {
            const int32_t polarity = (peak_mz > 0.0) ? 1 : -1;
            const double total_w = (polarity > 0) ? sh_w_pos[0] : sh_w_neg[0];
            const double sum_wx = (polarity > 0) ? sh_wx_pos[0] : sh_wx_neg[0];
            const double sum_wy = (polarity > 0) ? sh_wy_pos[0] : sh_wy_neg[0];
            if (!isfinite(total_w) || total_w < 1.0e-30) {
                s.expelled = 1;
                s.polarity = 0;
                s.x_c = device_quiet_nan();
                s.y_c = device_quiet_nan();
                s.total_w = 0.0;
            } else {
                s.expelled = 0;
                s.polarity = polarity;
                s.x_c = sum_wx / total_w;
                s.y_c = sum_wy / total_w;
                s.total_w = total_w;
            }
        }
        *summary_out = s;
    }
}

template <typename Scalar>
__global__ void vortex_pass2_reduce_kernel(
    VortexLayerDeviceParams l,
    const VortexPass1Summary * __restrict__ summary_in,
    double origin_x_m,
    double origin_y_m,
    double weight_power,
    double chirality_r_in_m,
    double local_energy_aperture_m,
    int enable_exchange,
    int enable_demag,
    int has_external_field,
    Vec3d hext,
    int has_conventional_dmi,
    Vec3d u_unit,
    Vec3d c1_unit,
    Vec3d c2_unit,
    Vec3d c3_unit,
    VortexPass2Partial * __restrict__ partials)
{
    const VortexPass1Summary summary = *summary_in;
    if (summary.expelled != 0) {
        if (threadIdx.x == 0u) {
            partials[blockIdx.x] = VortexPass2Partial{0.0, 0.0, 0.0, 0.0};
        }
        return;
    }

    __shared__ double sh_w_r2[kObsBlockSize];
    __shared__ double sh_circ_num[kObsBlockSize];
    __shared__ double sh_circ_den[kObsBlockSize];
    __shared__ double sh_e_core[kObsBlockSize];

    double local_w_r2 = 0.0;
    double local_circ_num = 0.0;
    double local_circ_den = 0.0;
    double local_e_core = 0.0;

    const uint32_t nx = l.nx;
    const uint32_t ny = l.ny;
    const double dx = l.dx;
    const double dy = l.dy;
    const double dz = l.dz;
    const double vol = dx * dy * dz;
    const double r_in_sq = chirality_r_in_m * chirality_r_in_m;
    const double r_ap_sq = local_energy_aperture_m * local_energy_aperture_m;
    const double pol_f = static_cast<double>(summary.polarity);
    const uint64_t xy_count = static_cast<uint64_t>(nx) * static_cast<uint64_t>(ny);
    const uint64_t stride = static_cast<uint64_t>(gridDim.x) * static_cast<uint64_t>(blockDim.x);

    for (uint64_t i = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
         i < l.cell_count;
         i += stride) {
        if (l.active_mask != nullptr && l.active_mask[i] == 0u) {
            continue;
        }
        const uint64_t xy = i % xy_count;
        const uint32_t iy = static_cast<uint32_t>(xy / nx);
        const uint32_t ix = static_cast<uint32_t>(xy - static_cast<uint64_t>(iy) * nx);
        const double x_m = origin_x_m + (static_cast<double>(ix) + 0.5) * dx;
        const double y_m = origin_y_m + (static_cast<double>(iy) + 0.5) * dy;
        const double dx_c = x_m - summary.x_c;
        const double dy_c = y_m - summary.y_c;
        const double r_sq = dx_c * dx_c + dy_c * dy_c;

        const Vec3d m = read_vec_f64<Scalar>(l.m, i);
        const double pmz = pol_f * m.z;
        if (pmz > 0.0) {
            local_w_r2 += pow(pmz, weight_power) * r_sq;
        }

        if (r_sq >= r_in_sq) {
            const double r = sqrt(r_sq);
            const double m_perp = hypot(m.x, m.y);
            local_circ_num += dx_c * m.y - dy_c * m.x;
            local_circ_den += r * m_perp;
        }

        if (r_sq <= r_ap_sq) {
            const double ms_i =
                (sizeof(Scalar) == sizeof(double) && l.ms_field != nullptr)
                    ? l.ms_field[i]
                    : l.ms;
            const double w_mag = kMu0 * ms_i * vol;
            double cell_e = 0.0;
            if (enable_exchange != 0 && l.h_ex.x != nullptr) {
                cell_e += -0.5 * w_mag * dot_v3(m, read_vec_f64<Scalar>(l.h_ex, i));
            }
            if (enable_demag != 0 && l.h_demag.x != nullptr) {
                cell_e += -0.5 * w_mag * dot_v3(m, read_vec_f64<Scalar>(l.h_demag, i));
            }
            if (has_external_field != 0) {
                cell_e += -w_mag * dot_v3(m, hext);
            }
            if (l.has_uniaxial_anisotropy != 0) {
                const double ku1_i =
                    (sizeof(Scalar) == sizeof(double) && l.ku1_field != nullptr)
                        ? l.ku1_field[i]
                        : l.Ku1;
                const double ku2_i =
                    (sizeof(Scalar) == sizeof(double) && l.ku2_field != nullptr)
                        ? l.ku2_field[i]
                        : l.Ku2;
                const Vec3d u_i =
                    (sizeof(Scalar) == sizeof(double) && l.anis_ux != nullptr)
                        ? Vec3d{l.anis_ux[i], l.anis_uy[i], l.anis_uz[i]}
                        : u_unit;
                const double a = dot_v3(m, u_i);
                const double a2 = a * a;
                cell_e += -vol * (ku1_i * a2 + ku2_i * a2 * a2);
            }
            if (l.has_cubic_anisotropy != 0) {
                double p = dot_v3(m, c1_unit);
                double q = dot_v3(m, c2_unit);
                double r = dot_v3(m, c3_unit);
                p *= p;
                q *= q;
                r *= r;
                const double sigma = p * q + q * r + p * r;
                cell_e += vol * (l.Kc1 * sigma + l.Kc2 * p * q * r + l.Kc3 * sigma * sigma);
            }
            if (has_conventional_dmi != 0 && l.h_dmi.x != nullptr) {
                cell_e += -0.5 * w_mag * dot_v3(m, read_vec_f64<Scalar>(l.h_dmi, i));
            }
            if (l.has_rotated_interfacial_dmi != 0 && l.h_rotated_dmi.x != nullptr) {
                cell_e += -0.5 * w_mag * dot_v3(m, read_vec_f64<Scalar>(l.h_rotated_dmi, i));
            }
            local_e_core += cell_e;
        }
    }

    const uint32_t tid = threadIdx.x;
    sh_w_r2[tid] = local_w_r2;
    sh_circ_num[tid] = local_circ_num;
    sh_circ_den[tid] = local_circ_den;
    sh_e_core[tid] = local_e_core;
    __syncthreads();

    for (uint32_t s = kObsBlockSize / 2u; s > 0u; s >>= 1u) {
        if (tid < s) {
            sh_w_r2[tid] += sh_w_r2[tid + s];
            sh_circ_num[tid] += sh_circ_num[tid + s];
            sh_circ_den[tid] += sh_circ_den[tid + s];
            sh_e_core[tid] += sh_e_core[tid + s];
        }
        __syncthreads();
    }

    if (tid == 0u) {
        partials[blockIdx.x] = VortexPass2Partial{
            sh_w_r2[0],
            sh_circ_num[0],
            sh_circ_den[0],
            sh_e_core[0],
        };
    }
}

__global__ void vortex_pass2_finish_kernel(
    const VortexPass1Summary * __restrict__ summary_in,
    const VortexPass2Partial * __restrict__ partials,
    uint32_t block_count,
    double current_time_s,
    fullmag_vortex_core_state_v1 * __restrict__ out_vortex)
{
    __shared__ double sh_w_r2[kObsBlockSize];
    __shared__ double sh_circ_num[kObsBlockSize];
    __shared__ double sh_circ_den[kObsBlockSize];
    __shared__ double sh_e_core[kObsBlockSize];

    double local_w_r2 = 0.0;
    double local_circ_num = 0.0;
    double local_circ_den = 0.0;
    double local_e_core = 0.0;

    for (uint32_t i = threadIdx.x; i < block_count; i += kObsBlockSize) {
        const VortexPass2Partial p = partials[i];
        local_w_r2 += p.sum_w_r2;
        local_circ_num += p.circ_num;
        local_circ_den += p.circ_den;
        local_e_core += p.e_core_j;
    }

    const uint32_t tid = threadIdx.x;
    sh_w_r2[tid] = local_w_r2;
    sh_circ_num[tid] = local_circ_num;
    sh_circ_den[tid] = local_circ_den;
    sh_e_core[tid] = local_e_core;
    __syncthreads();

    for (uint32_t s = kObsBlockSize / 2u; s > 0u; s >>= 1u) {
        if (tid < s) {
            sh_w_r2[tid] += sh_w_r2[tid + s];
            sh_circ_num[tid] += sh_circ_num[tid + s];
            sh_circ_den[tid] += sh_circ_den[tid + s];
            sh_e_core[tid] += sh_e_core[tid + s];
        }
        __syncthreads();
    }

    if (tid == 0u) {
        const VortexPass1Summary summary = *summary_in;
        fullmag_vortex_core_state_v1 state{};
        state.prefix.abi_version = FULLMAG_MTJ_ABI_V1;
        state.prefix.struct_version = FULLMAG_MTJ_STRUCT_VERSION_V1;
        state.prefix.struct_size =
            static_cast<uint32_t>(sizeof(fullmag_vortex_core_state_v1));
        state.prefix.reserved_flags = 0u;
        state.prefix.required_features = 0u;
        state.prefix.reserved0 = 0u;
        state.time_s = current_time_s;

        if (summary.expelled != 0) {
            const double qnan = device_quiet_nan();
            state.x_core_m = qnan;
            state.y_core_m = qnan;
            state.core_radius_m = qnan;
            state.core_local_energy_j = qnan;
            state.polarity = 0;
            state.chirality = 0;
        } else {
            state.x_core_m = summary.x_c;
            state.y_core_m = summary.y_c;
            state.core_radius_m = sqrt(fmax(0.0, sh_w_r2[0] / summary.total_w));
            state.core_local_energy_j = sh_e_core[0];
            state.polarity = summary.polarity;
            const double circ_raw =
                (sh_circ_den[0] > 1.0e-30) ? (sh_circ_num[0] / sh_circ_den[0]) : 0.0;
            state.chirality = (circ_raw > 0.0) ? 1 : ((circ_raw < 0.0) ? -1 : 0);
        }
        *out_vortex = state;
    }
}

template <typename Scalar>
__global__ void vortex_pass3_multicore_kernel(
    const Scalar * __restrict__ m_z,
    const uint8_t * __restrict__ active_mask,
    const VortexPass1Summary * __restrict__ summary_in,
    fullmag_vortex_core_state_v1 * __restrict__ out_vortex,
    uint64_t cell_count,
    uint32_t nx,
    uint32_t ny,
    double dx,
    double dy,
    double origin_x_m,
    double origin_y_m,
    double min_abs_mz,
    double chirality_r_in_m)
{
    static_assert(
        sizeof(uint32_t) == sizeof(unsigned int),
        "uint32_t must match unsigned int for atomicOr");

    const VortexPass1Summary summary = *summary_in;
    if (summary.expelled != 0) {
        return;
    }

    const double core_radius_m = out_vortex->core_radius_m;
    const double excl_r = fmax(3.0 * core_radius_m, 2.0 * chirality_r_in_m);
    const double excl_r_sq = excl_r * excl_r;
    const uint64_t xy_count = static_cast<uint64_t>(nx) * static_cast<uint64_t>(ny);
    const uint64_t stride = static_cast<uint64_t>(gridDim.x) * static_cast<uint64_t>(blockDim.x);

    __shared__ uint32_t block_found;
    if (threadIdx.x == 0u) {
        block_found = 0u;
    }
    __syncthreads();

    uint32_t local_found = 0u;
    for (uint64_t i = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
         i < cell_count;
         i += stride) {
        if (active_mask != nullptr && active_mask[i] == 0u) {
            continue;
        }
        const double abs_mz = fabs(static_cast<double>(m_z[i]));
        if (abs_mz < min_abs_mz) {
            continue;
        }
        const uint64_t xy = i % xy_count;
        const uint32_t iy = static_cast<uint32_t>(xy / nx);
        const uint32_t ix = static_cast<uint32_t>(xy - static_cast<uint64_t>(iy) * nx);
        const double x_m = origin_x_m + (static_cast<double>(ix) + 0.5) * dx;
        const double y_m = origin_y_m + (static_cast<double>(iy) + 0.5) * dy;
        const double dx_c = x_m - summary.x_c;
        const double dy_c = y_m - summary.y_c;
        if (dx_c * dx_c + dy_c * dy_c > excl_r_sq) {
            local_found = 1u;
            break;
        }
    }

    if (local_found != 0u) {
        atomicOr(reinterpret_cast<unsigned int *>(&block_found), 1u);
    }
    __syncthreads();

    if (threadIdx.x == 0u && block_found != 0u) {
        atomicOr(
            reinterpret_cast<unsigned int *>(&out_vortex->prefix.reserved_flags),
            static_cast<unsigned int>(FULLMAG_VORTEX_FLAG_MULTI_CORE_DETECTED));
    }
}

template <typename T>
void free_obs_dev_ptr(Context &ctx, T *&ptr) {
    if (ptr != nullptr) {
        (void)context_gpu_workspace_cuda_free(ctx, ptr);
        ptr = nullptr;
    }
}

template <typename T>
void free_obs_pinned_ptr(T *&ptr) {
    if (ptr != nullptr) {
        (void)cudaFreeHost(ptr);
        ptr = nullptr;
    }
}

} // namespace

struct MultilayerMtjObservablesState {
    bool vortex_enabled = false;
    uint32_t target_layer_index = 0;
    double min_abs_mz = 0.5;
    double weight_power = 4.0;
    double chirality_r_in_m = 15.0e-9;
    double local_energy_aperture_m = 16.0e-9;
    double origin_x_m = 0.0;
    double origin_y_m = 0.0;

    uint32_t max_blocks = 0;
    VortexPass1Partial *d_pass1_partials = nullptr;
    VortexPass1Summary *d_pass1_summary = nullptr;
    VortexPass2Partial *d_pass2_partials = nullptr;

    fullmag_mtj_electrical_observables_v1 *d_out_electrical = nullptr;
    fullmag_vortex_core_state_v1 *d_out_vortex = nullptr;

    fullmag_mtj_electrical_observables_v1 *h_out_electrical_pinned = nullptr;
    fullmag_vortex_core_state_v1 *h_out_vortex_pinned = nullptr;
};

void context_destroy_multilayer_mtj_observables(Context &ctx) {
    if (ctx.mtj_observables == nullptr) {
        return;
    }
    MultilayerMtjObservablesState *obs = ctx.mtj_observables;
    free_obs_dev_ptr(ctx, obs->d_pass1_partials);
    free_obs_dev_ptr(ctx, obs->d_pass1_summary);
    free_obs_dev_ptr(ctx, obs->d_pass2_partials);
    free_obs_dev_ptr(ctx, obs->d_out_electrical);
    free_obs_dev_ptr(ctx, obs->d_out_vortex);
    free_obs_pinned_ptr(obs->h_out_electrical_pinned);
    free_obs_pinned_ptr(obs->h_out_vortex_pinned);
    delete obs;
    ctx.mtj_observables = nullptr;
}

bool context_mtj_observables_vortex_enabled(const Context &ctx) {
    return ctx.mtj_observables != nullptr && ctx.mtj_observables->vortex_enabled;
}

bool context_configure_multilayer_mtj_observables_v1(
    Context &ctx,
    const fullmag_mtj_vortex_tracker_config_v1 *config,
    bool &out_abi_error)
{
    out_abi_error = false;
    if (config == nullptr) {
        out_abi_error = true;
        ctx.last_error = "mtj_vortex_tracker_config_v1 pointer is null";
        return false;
    }
    if (config->prefix.abi_version != FULLMAG_MTJ_ABI_V1 ||
        config->prefix.struct_version != FULLMAG_MTJ_STRUCT_VERSION_V1 ||
        config->prefix.struct_size != sizeof(fullmag_mtj_vortex_tracker_config_v1) ||
        config->prefix.reserved_flags != 0u ||
        config->prefix.reserved0 != 0u ||
        (config->prefix.required_features & ~FULLMAG_MTJ_KNOWN_FEATURES_V1) != 0u) {
        out_abi_error = true;
        ctx.last_error = "mtj_vortex_tracker_config_v1 ABI prefix mismatch";
        return false;
    }
    if (config->enabled != 0u && config->enabled != 1u) {
        ctx.last_error = "mtj_vortex_tracker_config_v1.enabled must be 0 or 1";
        return false;
    }

    const bool is_multilayer = ctx.has_multilayer_plan_v2 && !ctx.multilayer_layers.empty();
    const bool single_grid_vortex = !ctx.has_multilayer_plan_v2 && ctx.cell_count > 0u &&
        config->enabled != 0u && config->target_layer_index == 0u;
    if (!is_multilayer && !single_grid_vortex) {
        ctx.last_error =
            "mtj_observables_v1 requires a prepared multilayer v2 or single-grid handle";
        return false;
    }

    const bool vortex_enabled = config->enabled != 0u;
    uint32_t max_blocks = 0u;
    if (vortex_enabled) {
        if (is_multilayer && config->target_layer_index >= ctx.multilayer_layers.size()) {
            ctx.last_error = "mtj_vortex_tracker_config_v1.target_layer_index out of range";
            return false;
        }
        if (!is_multilayer && config->target_layer_index != 0u) {
            ctx.last_error =
                "mtj_vortex_tracker_config_v1.target_layer_index out of range for single-grid";
            return false;
        }
        if (!std::isfinite(config->min_abs_mz) ||
            config->min_abs_mz < 0.0 ||
            config->min_abs_mz > 1.0) {
            ctx.last_error = "mtj_vortex_tracker_config_v1.min_abs_mz must be in [0, 1]";
            return false;
        }
        if (!std::isfinite(config->weight_power) || config->weight_power <= 0.0) {
            ctx.last_error = "mtj_vortex_tracker_config_v1.weight_power must be finite and > 0";
            return false;
        }
        if (!std::isfinite(config->chirality_r_in_m) || config->chirality_r_in_m < 0.0) {
            ctx.last_error = "mtj_vortex_tracker_config_v1.chirality_r_in_m must be finite and >= 0";
            return false;
        }
        if (!std::isfinite(config->local_energy_aperture_m) ||
            config->local_energy_aperture_m <= 0.0) {
            ctx.last_error =
                "mtj_vortex_tracker_config_v1.local_energy_aperture_m must be finite and > 0";
            return false;
        }
        if (!std::isfinite(config->origin_x_m) || !std::isfinite(config->origin_y_m)) {
            ctx.last_error = "mtj_vortex_tracker_config_v1 origin coordinates must be finite";
            return false;
        }
        const uint64_t layer_cells = is_multilayer
            ? ctx.multilayer_layers[config->target_layer_index].cell_count
            : ctx.cell_count;
        if (layer_cells == 0u) {
            ctx.last_error = "mtj_vortex_tracker_config_v1 target layer has zero cells";
            return false;
        }
        const uint64_t raw_blocks = (layer_cells + kObsBlockSize - 1u) / kObsBlockSize;
        max_blocks = static_cast<uint32_t>(
            std::min<uint64_t>(kObsMaxBlocks, std::max<uint64_t>(1u, raw_blocks)));
    }

    const bool setup_extension = ctx.gpu_workspace_setup_complete;
    context_destroy_multilayer_mtj_observables(ctx);

    auto *obs = new (std::nothrow) MultilayerMtjObservablesState();
    if (obs == nullptr) {
        ctx.last_error = "failed to allocate MultilayerMtjObservablesState";
        return false;
    }
    ctx.mtj_observables = obs;
    obs->vortex_enabled = vortex_enabled;
    obs->target_layer_index = config->target_layer_index;
    obs->min_abs_mz = config->min_abs_mz;
    obs->weight_power = config->weight_power;
    obs->chirality_r_in_m = config->chirality_r_in_m;
    obs->local_energy_aperture_m = config->local_energy_aperture_m;
    obs->origin_x_m = config->origin_x_m;
    obs->origin_y_m = config->origin_y_m;
    obs->max_blocks = max_blocks;

    auto fail = [&](const char *op, cudaError_t err) {
        set_cuda_error(ctx, op, err);
        context_destroy_multilayer_mtj_observables(ctx);
        if (setup_extension) {
            context_mark_gpu_workspace_setup_complete(ctx);
        }
        return false;
    };

    cudaError_t err = context_gpu_workspace_cuda_malloc(
        ctx, &obs->d_out_electrical, sizeof(fullmag_mtj_electrical_observables_v1));
    if (err != cudaSuccess) {
        return fail("cudaMalloc(mtj_obs_d_out_electrical)", err);
    }
    err = cudaHostAlloc(
        reinterpret_cast<void **>(&obs->h_out_electrical_pinned),
        sizeof(fullmag_mtj_electrical_observables_v1),
        cudaHostAllocPortable);
    if (err != cudaSuccess) {
        return fail("cudaHostAlloc(mtj_obs_h_out_electrical)", err);
    }

    if (vortex_enabled) {
        err = context_gpu_workspace_cuda_malloc(
            ctx,
            &obs->d_pass1_partials,
            static_cast<size_t>(max_blocks) * sizeof(VortexPass1Partial));
        if (err != cudaSuccess) {
            return fail("cudaMalloc(mtj_obs_pass1_partials)", err);
        }
        err = context_gpu_workspace_cuda_malloc(
            ctx, &obs->d_pass1_summary, sizeof(VortexPass1Summary));
        if (err != cudaSuccess) {
            return fail("cudaMalloc(mtj_obs_pass1_summary)", err);
        }
        err = context_gpu_workspace_cuda_malloc(
            ctx,
            &obs->d_pass2_partials,
            static_cast<size_t>(max_blocks) * sizeof(VortexPass2Partial));
        if (err != cudaSuccess) {
            return fail("cudaMalloc(mtj_obs_pass2_partials)", err);
        }
        err = context_gpu_workspace_cuda_malloc(
            ctx, &obs->d_out_vortex, sizeof(fullmag_vortex_core_state_v1));
        if (err != cudaSuccess) {
            return fail("cudaMalloc(mtj_obs_d_out_vortex)", err);
        }
        err = cudaHostAlloc(
            reinterpret_cast<void **>(&obs->h_out_vortex_pinned),
            sizeof(fullmag_vortex_core_state_v1),
            cudaHostAllocPortable);
        if (err != cudaSuccess) {
            return fail("cudaHostAlloc(mtj_obs_h_out_vortex)", err);
        }
    }

    if (setup_extension) {
        context_mark_gpu_workspace_setup_complete(ctx);
    }
    ctx.last_error.clear();
    return true;
}

bool context_snapshot_multilayer_mtj_observables_v1(
    Context &ctx,
    fullmag_mtj_electrical_observables_v1 *out_electrical,
    fullmag_vortex_core_state_v1 *out_vortex)
{
    if (out_electrical == nullptr && out_vortex == nullptr) {
        ctx.last_error =
            "snapshot_mtj_observables_v1 requires at least one non-null output pointer";
        return false;
    }
    if (ctx.mtj_observables == nullptr) {
        ctx.last_error =
            "snapshot_mtj_observables_v1 requires prior configure_mtj_observables_v1";
        return false;
    }
    MultilayerMtjObservablesState &obs = *ctx.mtj_observables;

    const bool is_multilayer = ctx.has_multilayer_plan_v2;
    MtjDeviceObservableView mtj_view{};
    if (out_electrical != nullptr) {
        if (!is_multilayer) {
            ctx.last_error =
                "snapshot_mtj_observables_v1 electrical output requires multilayer v2 handle";
            return false;
        }
        mtj_view = context_mtj_observable_view(ctx);
        if (!mtj_view.valid || mtj_view.d_circuit_stage_state == nullptr) {
            ctx.last_error =
                "snapshot_mtj_observables_v1 electrical output requires configured MTJ transport and circuit";
            return false;
        }
    }
    if (out_vortex != nullptr) {
        if (!obs.vortex_enabled ||
            (is_multilayer && obs.target_layer_index >= ctx.multilayer_layers.size()) ||
            (!is_multilayer && ctx.cell_count == 0u)) {
            ctx.last_error =
                "snapshot_mtj_observables_v1 vortex output requires vortex tracking enabled in configure_mtj_observables_v1";
            return false;
        }
    }

    if (!context_begin_compute_stream_work(ctx, "context_snapshot_multilayer_mtj_observables_v1")) {
        return false;
    }
    const cudaStream_t stream = context_compute_stream(ctx);

    if (out_electrical != nullptr) {
        mtj_electrical_observables_kernel<<<1, 1, 0, stream>>>(
            mtj_view.d_circuit_stage_state,
            mtj_view.r_series_ohm,
            mtj_view.r_p_ref_ohm,
            mtj_view.v_breakdown_v,
            mtj_view.rf_power_w,
            mtj_view.v_dc_baseline_v,
            obs.d_out_electrical);
    }

    if (out_vortex != nullptr) {
        const DeviceMultilayerLayer *layer = is_multilayer
            ? &ctx.multilayer_layers[obs.target_layer_index]
            : nullptr;
        const bool is_fp64 = (ctx.precision == FULLMAG_FDM_PRECISION_DOUBLE);
        const double *ms_fld = (layer != nullptr) ? layer->ms_field : ctx.ms_field;
        const double *ku1_fld = (layer != nullptr) ? layer->ku1_field : ctx.ku1_field;
        const double *ku2_fld = (layer != nullptr) ? layer->ku2_field : ctx.ku2_field;
        const double *ax_x = (layer != nullptr) ? layer->anisotropy_axis_x : ctx.anisotropy_axis_x;
        const double *ax_y = (layer != nullptr) ? layer->anisotropy_axis_y : ctx.anisotropy_axis_y;
        const double *ax_z = (layer != nullptr) ? layer->anisotropy_axis_z : ctx.anisotropy_axis_z;
        const bool has_uni =
            ((layer != nullptr) ? layer->has_uniaxial_anisotropy : ctx.has_uniaxial_anisotropy) ||
            (is_fp64 && (ku1_fld != nullptr || ku2_fld != nullptr));
        const bool has_cub =
            (layer != nullptr) ? layer->has_cubic_anisotropy : ctx.has_cubic_anisotropy;
        const bool has_rot_dmi =
            (layer != nullptr) ? layer->has_rotated_interfacial_dmi : ctx.has_rotated_interfacial_dmi;
        double u[3] = {0.0, 0.0, 0.0};
        double c1[3] = {0.0, 0.0, 0.0};
        double c2[3] = {0.0, 0.0, 0.0};
        double c3[3] = {0.0, 0.0, 0.0};
        if (has_uni) {
            normalize_axis_host((layer != nullptr) ? layer->anisU : ctx.anisU, u);
        }
        if (has_cub) {
            normalize_axis_host((layer != nullptr) ? layer->cubic_axis1 : ctx.cubic_axis1, c1);
            normalize_axis_host((layer != nullptr) ? layer->cubic_axis2 : ctx.cubic_axis2, c2);
            c3[0] = c1[1] * c2[2] - c1[2] * c2[1];
            c3[1] = c1[2] * c2[0] - c1[0] * c2[2];
            c3[2] = c1[0] * c2[1] - c1[1] * c2[0];
        }
        const Vec3d hext{ctx.external_field[0], ctx.external_field[1], ctx.external_field[2]};
        const Vec3d u_unit{u[0], u[1], u[2]};
        const Vec3d c1_unit{c1[0], c1[1], c1[2]};
        const Vec3d c2_unit{c2[0], c2[1], c2[2]};
        const Vec3d c3_unit{c3[0], c3[1], c3[2]};
        const int has_conv_dmi =
            (is_multilayer && (ctx.has_interfacial_dmi || ctx.has_bulk_dmi)) ? 1 : 0;
        const uint32_t blocks = obs.max_blocks;
        const DeviceVectorField &m_field = (layer != nullptr) ? layer->m : ctx.m;
        const uint8_t *active_mask_ptr = (layer != nullptr) ? layer->active_mask : ctx.active_mask;
        const uint64_t cell_count = (layer != nullptr) ? layer->cell_count : ctx.cell_count;
        const uint32_t nx = (layer != nullptr) ? layer->native_grid.nx : ctx.nx;
        const uint32_t ny = (layer != nullptr) ? layer->native_grid.ny : ctx.ny;
        const double dx = (layer != nullptr) ? layer->native_grid.dx : ctx.dx;
        const double dy = (layer != nullptr) ? layer->native_grid.dy : ctx.dy;
        const double dz = (layer != nullptr) ? layer->native_grid.dz : ctx.dz;

        if (is_fp64) {
            vortex_pass1_reduce_kernel<double><<<blocks, kObsBlockSize, 0, stream>>>(
                reinterpret_cast<const double *>(m_field.z),
                active_mask_ptr,
                cell_count,
                nx,
                ny,
                dx,
                dy,
                obs.origin_x_m,
                obs.origin_y_m,
                obs.weight_power,
                obs.d_pass1_partials);
        } else {
            vortex_pass1_reduce_kernel<float><<<blocks, kObsBlockSize, 0, stream>>>(
                reinterpret_cast<const float *>(m_field.z),
                active_mask_ptr,
                cell_count,
                nx,
                ny,
                dx,
                dy,
                obs.origin_x_m,
                obs.origin_y_m,
                obs.weight_power,
                obs.d_pass1_partials);
        }

        vortex_pass1_finish_kernel<<<1, kObsBlockSize, 0, stream>>>(
            obs.d_pass1_partials,
            blocks,
            obs.min_abs_mz,
            obs.d_pass1_summary);

        VortexLayerDeviceParams layer_params{};
        layer_params.m = m_field;
        layer_params.h_ex = (layer != nullptr) ? layer->h_ex : ctx.h_ex;
        layer_params.h_demag = (layer != nullptr) ? layer->h_demag : ctx.h_demag;
        layer_params.h_dmi = (layer != nullptr) ? layer->h_dmi : DeviceVectorField{};
        layer_params.h_rotated_dmi = (layer != nullptr) ? layer->h_rotated_dmi : ctx.h_rotated_dmi;
        layer_params.active_mask = active_mask_ptr;
        layer_params.cell_count = cell_count;
        layer_params.nx = nx;
        layer_params.ny = ny;
        layer_params.dx = dx;
        layer_params.dy = dy;
        layer_params.dz = dz;
        layer_params.ms = (layer != nullptr) ? layer->material.saturation_magnetisation : ctx.Ms;
        layer_params.has_uniaxial_anisotropy = has_uni ? 1 : 0;
        layer_params.Ku1 = (layer != nullptr) ? layer->Ku1 : ctx.Ku1;
        layer_params.Ku2 = (layer != nullptr) ? layer->Ku2 : ctx.Ku2;
        layer_params.has_cubic_anisotropy = has_cub ? 1 : 0;
        layer_params.Kc1 = (layer != nullptr) ? layer->Kc1 : ctx.Kc1;
        layer_params.Kc2 = (layer != nullptr) ? layer->Kc2 : ctx.Kc2;
        layer_params.Kc3 = (layer != nullptr) ? layer->Kc3 : ctx.Kc3;
        layer_params.has_rotated_interfacial_dmi = has_rot_dmi ? 1 : 0;
        layer_params.ms_field = is_fp64 ? ms_fld : nullptr;
        layer_params.ku1_field = is_fp64 ? ku1_fld : nullptr;
        layer_params.ku2_field = is_fp64 ? ku2_fld : nullptr;
        layer_params.anis_ux = is_fp64 ? ax_x : nullptr;
        layer_params.anis_uy = is_fp64 ? ax_y : nullptr;
        layer_params.anis_uz = is_fp64 ? ax_z : nullptr;

        if (is_fp64) {
            vortex_pass2_reduce_kernel<double><<<blocks, kObsBlockSize, 0, stream>>>(
                layer_params,
                obs.d_pass1_summary,
                obs.origin_x_m,
                obs.origin_y_m,
                obs.weight_power,
                obs.chirality_r_in_m,
                obs.local_energy_aperture_m,
                ctx.enable_exchange ? 1 : 0,
                ctx.enable_demag ? 1 : 0,
                ctx.has_external_field ? 1 : 0,
                hext,
                has_conv_dmi,
                u_unit,
                c1_unit,
                c2_unit,
                c3_unit,
                obs.d_pass2_partials);
        } else {
            vortex_pass2_reduce_kernel<float><<<blocks, kObsBlockSize, 0, stream>>>(
                layer_params,
                obs.d_pass1_summary,
                obs.origin_x_m,
                obs.origin_y_m,
                obs.weight_power,
                obs.chirality_r_in_m,
                obs.local_energy_aperture_m,
                ctx.enable_exchange ? 1 : 0,
                ctx.enable_demag ? 1 : 0,
                ctx.has_external_field ? 1 : 0,
                hext,
                has_conv_dmi,
                u_unit,
                c1_unit,
                c2_unit,
                c3_unit,
                obs.d_pass2_partials);
        }

        vortex_pass2_finish_kernel<<<1, kObsBlockSize, 0, stream>>>(
            obs.d_pass1_summary,
            obs.d_pass2_partials,
            blocks,
            ctx.current_time,
            obs.d_out_vortex);

        if (is_fp64) {
            vortex_pass3_multicore_kernel<double><<<blocks, kObsBlockSize, 0, stream>>>(
                reinterpret_cast<const double *>(m_field.z),
                active_mask_ptr,
                obs.d_pass1_summary,
                obs.d_out_vortex,
                cell_count,
                nx,
                ny,
                dx,
                dy,
                obs.origin_x_m,
                obs.origin_y_m,
                obs.min_abs_mz,
                obs.chirality_r_in_m);
        } else {
            vortex_pass3_multicore_kernel<float><<<blocks, kObsBlockSize, 0, stream>>>(
                reinterpret_cast<const float *>(m_field.z),
                active_mask_ptr,
                obs.d_pass1_summary,
                obs.d_out_vortex,
                cell_count,
                nx,
                ny,
                dx,
                dy,
                obs.origin_x_m,
                obs.origin_y_m,
                obs.min_abs_mz,
                obs.chirality_r_in_m);
        }
    }

    cudaError_t err = cudaGetLastError();
    if (err == cudaSuccess && out_electrical != nullptr) {
        err = fullmag_fdm_receipt_cuda_memcpy_async(
            ctx,
            obs.h_out_electrical_pinned,
            obs.d_out_electrical,
            sizeof(fullmag_mtj_electrical_observables_v1),
            cudaMemcpyDeviceToHost,
            stream);
    }
    if (err == cudaSuccess && out_vortex != nullptr) {
        err = fullmag_fdm_receipt_cuda_memcpy_async(
            ctx,
            obs.h_out_vortex_pinned,
            obs.d_out_vortex,
            sizeof(fullmag_vortex_core_state_v1),
            cudaMemcpyDeviceToHost,
            stream);
    }
    if (err == cudaSuccess) {
        err = cudaStreamSynchronize(stream);
    }
    if (err != cudaSuccess) {
        set_cuda_error(ctx, "context_snapshot_multilayer_mtj_observables_v1", err);
        context_end_compute_stream_work(ctx, "context_snapshot_multilayer_mtj_observables_v1");
        return false;
    }
    if (!context_end_compute_stream_work(ctx, "context_snapshot_multilayer_mtj_observables_v1")) {
        return false;
    }

    if (out_electrical != nullptr) {
        *out_electrical = *obs.h_out_electrical_pinned;
    }
    if (out_vortex != nullptr) {
        *out_vortex = *obs.h_out_vortex_pinned;
    }
    ctx.last_error.clear();
    return true;
}

} // namespace fdm
} // namespace fullmag
