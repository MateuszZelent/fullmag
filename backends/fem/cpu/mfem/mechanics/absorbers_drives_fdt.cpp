/*
 * FEM CPU acoustic drives, displacement-form ADE-CFS-PML, and quadrature-point
 * consistent-mass/Kelvin-Voigt FDT Langevin noise implementation.
 */

#include "cpu/mfem/mechanics/absorbers_drives_fdt.hpp"

#include <algorithm>
#include <cmath>
#include <limits>

namespace fullmag::fem {
namespace {

constexpr double kPi = 3.14159265358979323846;
constexpr double kBoltzmann = 1.380649e-23;

inline uint64_t splitmix64_next(uint64_t &state) noexcept {
    uint64_t z = (state += 0x9e3779b97f4a7c15ull);
    z = (z ^ (z >> 30u)) * 0xbf58476d1ce4e5b9ull;
    z = (z ^ (z >> 27u)) * 0x94d049bb133111ebull;
    return z ^ (z >> 31u);
}

inline double u64_to_unit_open(uint64_t x) noexcept {
    // Map to (0, 1) strictly open so log(u1) is always finite.
    return (static_cast<double>(x >> 11u) + 0.5) * (1.0 / 9007199254740992.0);
}

} // namespace

bool TabulatedTimeEnvelope::evaluate(double t_s, double &out_val, std::string &error) const {
    error.clear();
    if (times_s.empty() || times_s.size() != values.size()) {
        error = "tabulated acoustic drive envelope is empty or malformed";
        return false;
    }
    if (!std::isfinite(t_s)) {
        error = "tabulated acoustic drive envelope received non-finite time";
        return false;
    }
    if (t_s < times_s.front() || t_s > times_s.back()) {
        if (extrapolation == EnvelopeExtrapolationPolicy::Error) {
            error =
                "tabulated_envelope_extrapolation_error: evaluation time lies outside "
                "[t_min, t_max] under Extrapolation::Error policy";
            return false;
        }
        if (extrapolation == EnvelopeExtrapolationPolicy::Zero) {
            out_val = 0.0;
            return true;
        }
        out_val = (t_s < times_s.front()) ? values.front() : values.back();
        return true;
    }
    if (times_s.size() == 1u) {
        out_val = values[0];
        return true;
    }
    auto it = std::lower_bound(times_s.begin(), times_s.end(), t_s);
    if (it == times_s.begin()) {
        out_val = values.front();
        return true;
    }
    if (it == times_s.end()) {
        out_val = values.back();
        return true;
    }
    const size_t idx1 = static_cast<size_t>(it - times_s.begin());
    if (times_s[idx1] == t_s) {
        out_val = values[idx1];
        return true;
    }
    const size_t idx0 = idx1 - 1u;
    if (interpolation == EnvelopeInterpolationPolicy::Previous) {
        out_val = values[idx0];
        return true;
    }
    const double t0 = times_s[idx0];
    const double t1 = times_s[idx1];
    const double denom = t1 - t0;
    const double alpha = (denom > 0.0) ? ((t_s - t0) / denom) : 0.0;
    out_val = (1.0 - alpha) * values[idx0] + alpha * values[idx1];
    return true;
}

bool DriveEnvelopeRuntimeSpec::evaluate(double t_s, double &out_val, std::string &error) const {
    error.clear();
    if (!std::isfinite(t_s)) {
        error = "drive envelope evaluation time must be finite";
        return false;
    }
    switch (kind) {
        case 0u:
            out_val = 1.0;
            return true;
        case 1u: // Constant: params[0] = value
            out_val = params[0];
            return true;
        case 2u: // Sinusoidal: [amplitude, frequency_hz, phase_rad, offset]
            out_val = params[3] + params[0] * std::sin(2.0 * kPi * params[1] * t_s + params[2]);
            return true;
        case 3u: // Pulse: [amplitude, t_on_s, t_off_s]
            out_val = (t_s >= params[1] && t_s <= params[2]) ? params[0] : 0.0;
            return true;
        case 4u: // PiecewiseLinear (clamped at endpoints, linear inside)
            return tabulated.evaluate(t_s, out_val, error);
        case 5u: { // Sinc: [amplitude, center_s, bandwidth_hz, offset]
            const double x = 2.0 * kPi * params[2] * (t_s - params[1]);
            const double s = (std::abs(x) < 1e-12) ? 1.0 : (std::sin(x) / x);
            out_val = params[3] + params[0] * s;
            return true;
        }
        case 6u: // Tabulated
            return tabulated.evaluate(t_s, out_val, error);
        default:
            error = "unrecognized FEM acoustic drive envelope kind=" + std::to_string(kind);
            return false;
    }
}

bool DriveEnvelopeRuntimeSpec::from_abi(
    const fullmag_fem_drive_envelope_desc_v1 &desc,
    DriveEnvelopeRuntimeSpec &out,
    std::string &error)
{
    error.clear();
    DriveEnvelopeRuntimeSpec spec{};
    spec.kind = desc.env_kind;
    for (int i = 0; i < 4; ++i) {
        if (!std::isfinite(desc.params[i])) {
            error = "FEM drive envelope parameter contains non-finite value";
            return false;
        }
        spec.params[static_cast<size_t>(i)] = desc.params[i];
    }
    if (spec.kind == 4u || spec.kind == 6u) {
        if (desc.point_count == 0u || desc.times_s == nullptr || desc.values == nullptr) {
            error = "FEM tabulated/piecewise-linear drive envelope requires non-empty times_s and values";
            return false;
        }
        spec.tabulated.times_s.assign(desc.times_s, desc.times_s + desc.point_count);
        spec.tabulated.values.assign(desc.values, desc.values + desc.point_count);
        for (uint64_t i = 0; i < desc.point_count; ++i) {
            if (!std::isfinite(spec.tabulated.times_s[i]) ||
                !std::isfinite(spec.tabulated.values[i])) {
                error = "FEM drive envelope table contains non-finite sample";
                return false;
            }
            if (i > 0u && spec.tabulated.times_s[i] <= spec.tabulated.times_s[i - 1u]) {
                error = "FEM drive envelope times_s must be strictly increasing";
                return false;
            }
        }
        if (spec.kind == 4u) {
            spec.tabulated.interpolation = EnvelopeInterpolationPolicy::Linear;
            spec.tabulated.extrapolation = EnvelopeExtrapolationPolicy::Hold;
        } else {
            if (desc.interp_mode == 0u) {
                spec.tabulated.interpolation = EnvelopeInterpolationPolicy::Linear;
            } else if (desc.interp_mode == 1u) {
                spec.tabulated.interpolation = EnvelopeInterpolationPolicy::Previous;
            } else {
                error = "unrecognized FEM tabulated drive envelope interp_mode";
                return false;
            }
            if (desc.extrap_mode == 0u) {
                spec.tabulated.extrapolation = EnvelopeExtrapolationPolicy::Zero;
            } else if (desc.extrap_mode == 1u) {
                spec.tabulated.extrapolation = EnvelopeExtrapolationPolicy::Hold;
            } else if (desc.extrap_mode == 2u) {
                spec.tabulated.extrapolation = EnvelopeExtrapolationPolicy::Error;
            } else {
                error = "unrecognized FEM tabulated drive envelope extrap_mode";
                return false;
            }
        }
    } else if (spec.kind > 6u) {
        error = "unrecognized FEM drive envelope env_kind=" + std::to_string(spec.kind);
        return false;
    }
    out = std::move(spec);
    return true;
}

bool MechanicalLoadRuntimeSpec::from_abi(
    const fullmag_fem_mech_load_desc_v1 &desc,
    MechanicalLoadRuntimeSpec &out,
    std::string &error)
{
    error.clear();
    if (desc.load_kind != 1u && desc.load_kind != 2u) {
        error = "unrecognized FEM mechanical load_kind=" + std::to_string(desc.load_kind);
        return false;
    }
    MechanicalLoadRuntimeSpec spec{};
    spec.load_kind = desc.load_kind;
    spec.region_marker = desc.region_marker;
    for (int i = 0; i < 6; ++i) {
        if (!std::isfinite(desc.values[i])) {
            error = "FEM mechanical load contains non-finite value";
            return false;
        }
        spec.values[static_cast<size_t>(i)] = desc.values[i];
    }
    out = spec;
    return true;
}

bool AcousticDriveRuntimeSpec::from_abi(
    const fullmag_fem_acoustic_drive_desc_v1 &desc,
    AcousticDriveRuntimeSpec &out,
    std::string &error)
{
    error.clear();
    if (desc.drive_kind != kFemAcousticDriveIdtSurface &&
        desc.drive_kind != kFemAcousticDrivePicosecondLaser &&
        desc.drive_kind != kFemAcousticDriveHarmonicTraction) {
        error = "unrecognized FEM acoustic drive_kind=" + std::to_string(desc.drive_kind);
        return false;
    }
    AcousticDriveRuntimeSpec spec{};
    spec.kind = desc.drive_kind;
    spec.face_selector_mask = desc.target_marker & 0x7fu;
    spec.region_marker = (desc.target_marker >> 16u) & 0xffffu;
    spec.amplitude_pa = {desc.geometry_params[0], desc.geometry_params[1], desc.geometry_params[2]};
    spec.k_vec_rad_m = {desc.geometry_params[3], desc.geometry_params[4], desc.geometry_params[5]};
    if (desc.drive_kind == kFemAcousticDriveIdtSurface) {
        spec.idt_aperture_m = desc.geometry_params[6];
        spec.idt_metallization_ratio =
            (desc.geometry_params[7] > 0.0) ? desc.geometry_params[7] : 0.5;
        spec.frequency_hz = desc.waveform_params[0];
        spec.phase_rad = desc.waveform_params[1];
        spec.idt_finger_pairs = (desc.waveform_params[2] > 0.0)
            ? static_cast<uint32_t>(std::llround(desc.waveform_params[2]))
            : 0u;
    } else if (desc.drive_kind == kFemAcousticDrivePicosecondLaser) {
        spec.optical_absorption_depth_m = desc.geometry_params[6];
        spec.spot_sigma_m = desc.geometry_params[7];
        spec.tau_cool_s = desc.waveform_params[0];
        spec.fluence_j_m2 = desc.waveform_params[2];
    } else {
        spec.frequency_hz = desc.waveform_params[0];
        spec.phase_rad = desc.waveform_params[1];
    }
    spec.pulse_duration_s = desc.waveform_params[3];
    spec.t0_s = desc.waveform_params[4];
    spec.spot_center_m = {desc.waveform_params[5], desc.waveform_params[6], desc.waveform_params[7]};
    for (int c = 0; c < 3; ++c) {
        if (!std::isfinite(spec.amplitude_pa[c]) || !std::isfinite(spec.k_vec_rad_m[c]) ||
            !std::isfinite(spec.spot_center_m[c])) {
            error = "FEM acoustic drive amplitude/k_vec/spot_center contains non-finite value";
            return false;
        }
    }
    if (!std::isfinite(spec.frequency_hz) || !std::isfinite(spec.phase_rad) ||
        !std::isfinite(spec.optical_absorption_depth_m) ||
        !std::isfinite(spec.spot_sigma_m) ||
        !std::isfinite(spec.fluence_j_m2) ||
        !std::isfinite(spec.pulse_duration_s) ||
        !std::isfinite(spec.tau_cool_s) ||
        !std::isfinite(spec.idt_aperture_m) ||
        !std::isfinite(spec.idt_metallization_ratio) ||
        !std::isfinite(spec.t0_s)) {
        error = "FEM acoustic drive scalar parameters must be finite";
        return false;
    }
    out = std::move(spec);
    return true;
}

#if FULLMAG_HAS_MFEM_STACK

bool AcousticDriveAssembler::configure(
    const MechanicalSubMeshSpace &mesh_space,
    const FemElasticOperators &ops,
    const std::vector<AcousticDriveRuntimeSpec> &drives,
    const std::vector<MechanicalLoadRuntimeSpec> &loads,
    std::string &error)
{
    error.clear();
    mesh_space_ = &mesh_space;
    ops_ = &ops;
    drives_ = drives;
    loads_ = loads;
    matched_bdr_elems_.clear();
    matched_bdr_elems_.resize(drives_.size());

    for (size_t i = 0; i < drives_.size(); ++i) {
        const auto &d = drives_[i];
        if (d.kind == kFemAcousticDriveIdtSurface ||
            d.kind == kFemAcousticDriveHarmonicTraction) {
            matched_bdr_elems_[i] =
                mesh_space_->match_boundary_facets(d.face_selector_mask, d.region_marker);
        }
    }
    return true;
}

bool AcousticDriveAssembler::add_drive_forces(
    double t_s,
    mfem::Vector &in_out_f_ext,
    std::string &error) const
{
    error.clear();
    if (drives_.empty() && loads_.empty()) {
        return true;
    }
    if (!mesh_space_ || !mesh_space_->submesh || !ops_) {
        error = "AcousticDriveAssembler not configured";
        return false;
    }

    mfem::Mesh &sub = *mesh_space_->submesh;
    const mfem::FiniteElementSpace &fespace = ops_->u_fespace();
    mfem::Vector x_phys(3);

    // 1. Static mechanical loads (BodyForce and PrescribedStress).
    if (!loads_.empty()) {
        mfem::Array<int> vdofs;
        mfem::Vector shape;
        mfem::DenseMatrix dshape_ref;
        mfem::DenseMatrix dshape_phys;
        for (const auto &load : loads_) {
            for (int e = 0; e < sub.GetNE(); ++e) {
                if (load.region_marker != 0u &&
                    static_cast<uint32_t>(sub.GetAttribute(e)) != load.region_marker) {
                    continue;
                }
                const mfem::FiniteElement &fe = *fespace.GetFE(e);
                mfem::ElementTransformation &tr = *sub.GetElementTransformation(e);
                get_element_interleaved_vdofs(fespace, e, vdofs);
                const int nd = fe.GetDof();
                shape.SetSize(nd);
                dshape_ref.SetSize(nd, 3);
                dshape_phys.SetSize(nd, 3);
                const mfem::IntegrationRule &ir =
                    mfem::IntRules.Get(fe.GetGeomType(), 2 * fe.GetOrder());

                for (int q = 0; q < ir.GetNPoints(); ++q) {
                    const mfem::IntegrationPoint &ip = ir.IntPoint(q);
                    tr.SetIntPoint(&ip);
                    const double w = ip.weight * tr.Weight();
                    if (load.load_kind == 1u) { // BodyForce [fx, fy, fz] (N/m^3)
                        fe.CalcShape(ip, shape);
                        for (int a = 0; a < nd; ++a) {
                            const double wa = w * shape(a);
                            for (int c = 0; c < 3; ++c) {
                                const int gi = (vdofs[3 * a + c] >= 0)
                                    ? vdofs[3 * a + c]
                                    : (-1 - vdofs[3 * a + c]);
                                const double si = (vdofs[3 * a + c] >= 0) ? 1.0 : -1.0;
                                in_out_f_ext(gi) += si * wa * load.values[static_cast<size_t>(c)];
                            }
                        }
                    } else if (load.load_kind == 2u) { // PrescribedStress [sxx, syy, szz, syz, sxz, sxy] (Pa)
                        // Total stress sigma = C eps - sigma_prescribed => K u = +int B^T sigma_prescribed dV
                        fe.CalcDShape(ip, dshape_ref);
                        mfem::Mult(dshape_ref, tr.InverseJacobian(), dshape_phys);
                        const auto &sv = load.values;
                        for (int a = 0; a < nd; ++a) {
                            const double gx = dshape_phys(a, 0);
                            const double gy = dshape_phys(a, 1);
                            const double gz = dshape_phys(a, 2);
                            const double f3[3] = {
                                gx * sv[0] + gy * sv[5] + gz * sv[4],
                                gy * sv[1] + gx * sv[5] + gz * sv[3],
                                gz * sv[2] + gy * sv[3] + gx * sv[4],
                            };
                            for (int c = 0; c < 3; ++c) {
                                const int gi = (vdofs[3 * a + c] >= 0)
                                    ? vdofs[3 * a + c]
                                    : (-1 - vdofs[3 * a + c]);
                                const double si = (vdofs[3 * a + c] >= 0) ? 1.0 : -1.0;
                                in_out_f_ext(gi) += si * w * f3[c];
                            }
                        }
                    }
                }
            }
        }
    }

    // 2. Time-dependent acoustic drives (IDT, Thomsen laser, Harmonic traction).
    for (size_t di = 0; di < drives_.size(); ++di) {
        const auto &d = drives_[di];

        // Evaluate temporal envelope (including strict Extrapolation::Error for Tabulated).
        double env = 1.0;
        if (d.envelope.is_active()) {
            if (!d.envelope.evaluate(t_s, env, error)) {
                return false;
            }
        } else if (d.has_tabulated_envelope) {
            if (!d.tabulated_envelope.evaluate(t_s, env, error)) {
                return false;
            }
        } else if (d.pulse_duration_s > 0.0 && d.kind != kFemAcousticDrivePicosecondLaser) {
            const double dt_rel = (t_s - d.t0_s) / d.pulse_duration_s;
            env = std::exp(-0.5 * dt_rel * dt_rel);
        }

        if (d.kind == kFemAcousticDriveIdtSurface ||
            d.kind == kFemAcousticDriveHarmonicTraction) {
            const auto &bdr_list = matched_bdr_elems_[di];
            mfem::Array<int> bvdofs;
            mfem::Vector bshape;
            const bool use_idt_finger_mask =
                (d.kind == kFemAcousticDriveIdtSurface && d.idt_finger_pairs > 0u && d.idt_aperture_m > 0.0);
            const double k_mag = std::sqrt(
                d.k_vec_rad_m[0] * d.k_vec_rad_m[0] +
                d.k_vec_rad_m[1] * d.k_vec_rad_m[1] +
                d.k_vec_rad_m[2] * d.k_vec_rad_m[2]);
            const double pitch_m = (k_mag > 1e-30) ? (2.0 * kPi / k_mag) : 0.0;
            const Vec3 idt_dir = (k_mag > 1e-30)
                ? Vec3{d.k_vec_rad_m[0] / k_mag, d.k_vec_rad_m[1] / k_mag, d.k_vec_rad_m[2] / k_mag}
                : Vec3{1.0, 0.0, 0.0};
            const int n_fingers = static_cast<int>(2u * d.idt_finger_pairs);
            const double half_pitch = 0.5 * pitch_m;
            const double half_finger_w =
                0.5 * std::clamp(d.idt_metallization_ratio, 0.05, 0.95) * half_pitch;
            const double half_ap = 0.5 * d.idt_aperture_m;

            for (int be : bdr_list) {
                const mfem::FiniteElement &bfe = *fespace.GetBE(be);
                mfem::ElementTransformation &btr = *sub.GetBdrElementTransformation(be);
                get_bdr_element_interleaved_vdofs(fespace, be, bvdofs);
                const int bnd = bfe.GetDof();
                bshape.SetSize(bnd);
                // Elevate quadrature order when evaluating discontinuous finger masks.
                const int bq_order = use_idt_finger_mask
                    ? std::max(6, 2 * bfe.GetOrder() + 4)
                    : (2 * bfe.GetOrder() + 2);
                const mfem::IntegrationRule &bir = mfem::IntRules.Get(bfe.GetGeomType(), bq_order);
                const Vec3 &bdr_n = mesh_space_->boundary_facets[static_cast<size_t>(be)].outward_normal;
                // In-plane transverse vector t = n x dir.
                const Vec3 idt_trans{
                    bdr_n[1] * idt_dir[2] - bdr_n[2] * idt_dir[1],
                    bdr_n[2] * idt_dir[0] - bdr_n[0] * idt_dir[2],
                    bdr_n[0] * idt_dir[1] - bdr_n[1] * idt_dir[0],
                };

                for (int q = 0; q < bir.GetNPoints(); ++q) {
                    const mfem::IntegrationPoint &ip = bir.IntPoint(q);
                    btr.SetIntPoint(&ip);
                    bfe.CalcShape(ip, bshape);
                    btr.Transform(ip, x_phys);
                    const double w = ip.weight * btr.Weight();

                    double scale = 0.0;
                    if (d.kind == kFemAcousticDriveIdtSurface) {
                        if (use_idt_finger_mask) {
                            const double rx = x_phys(0) - d.spot_center_m[0];
                            const double ry = x_phys(1) - d.spot_center_m[1];
                            const double rz = x_phys(2) - d.spot_center_m[2];
                            const double s_long = rx * idt_dir[0] + ry * idt_dir[1] + rz * idt_dir[2];
                            const double s_trans = rx * idt_trans[0] + ry * idt_trans[1] + rz * idt_trans[2];
                            if (std::abs(s_trans) <= half_ap && half_pitch > 0.0) {
                                const double shifted =
                                    s_long / half_pitch + 0.5 * static_cast<double>(n_fingers - 1);
                                const int k = static_cast<int>(std::llround(shifted));
                                if (k >= 0 && k < n_fingers) {
                                    const double dist_c =
                                        std::abs(shifted - static_cast<double>(k)) * half_pitch;
                                    if (dist_c <= half_finger_w) {
                                        const double polarity = ((k & 1) == 0) ? 1.0 : -1.0;
                                        scale = polarity * env *
                                            std::cos(2.0 * kPi * d.frequency_hz * t_s + d.phase_rad);
                                    }
                                }
                            }
                        } else {
                            const double kx =
                                d.k_vec_rad_m[0] * x_phys(0) +
                                d.k_vec_rad_m[1] * x_phys(1) +
                                d.k_vec_rad_m[2] * x_phys(2);
                            scale = env * std::cos(kx - 2.0 * kPi * d.frequency_hz * t_s + d.phase_rad);
                        }
                    } else {
                        scale = env * std::cos(2.0 * kPi * d.frequency_hz * t_s + d.phase_rad);
                    }
                    if (scale == 0.0) {
                        continue;
                    }
                    for (int a = 0; a < bnd; ++a) {
                        const double wa = w * bshape(a) * scale;
                        for (int c = 0; c < 3; ++c) {
                            const int gi = (bvdofs[3 * a + c] >= 0)
                                ? bvdofs[3 * a + c]
                                : (-1 - bvdofs[3 * a + c]);
                            const double si = (bvdofs[3 * a + c] >= 0) ? 1.0 : -1.0;
                            in_out_f_ext(gi) += si * wa * d.amplitude_pa[static_cast<size_t>(c)];
                        }
                    }
                }
            }
        } else if (d.kind == kFemAcousticDrivePicosecondLaser) {
            // Thomsen picosecond laser thermoelastic stress:
            //   sigma_laser(x, t) = -sigma_peak * g(t) * exp(-depth / zeta_opt) * spot(x) * I_3
            // Weak-form force: f_drive = -int B^T sigma_laser dV = +int (div w) * p_th(x, t) dV!
            double temporal = 1.0;
            if (d.envelope.is_active() || d.has_tabulated_envelope) {
                temporal = env;
            } else if (d.tau_cool_s > 0.0) {
                // Canonical two-exponential Thomsen thermal profile matching FDM:
                // g(t) = (1 - exp(-(t-t0)/tau_rise)) * exp(-(t-t0)/tau_cool) for t >= t0, else 0.
                if (t_s < d.t0_s) {
                    temporal = 0.0;
                } else {
                    const double dt = t_s - d.t0_s;
                    const double tau_rise = std::max(d.pulse_duration_s, 1e-30);
                    temporal = (1.0 - std::exp(-dt / tau_rise)) * std::exp(-dt / d.tau_cool_s);
                }
            } else if (d.pulse_duration_s > 0.0) {
                // Smooth causal step 0.5 * (1 + erf((t - t0) / (sqrt(2) * tau))) when tau_cool_s == 0
                temporal = 0.5 * (1.0 + std::erf((t_s - d.t0_s) / (std::sqrt(2.0) * d.pulse_duration_s)));
            } else {
                temporal = (t_s >= d.t0_s) ? 1.0 : 0.0;
            }
            if (temporal == 0.0) {
                continue;
            }

            // Determine illuminated surface coordinate (default top face z+ unless face_selector_mask specifies otherwise).
            int illum_face = 5; // z+
            for (int f = 0; f < 6; ++f) {
                if ((d.face_selector_mask & (1u << f)) != 0u) {
                    illum_face = f;
                    break;
                }
            }
            const int illum_axis = illum_face / 2;
            const bool illum_is_max = (illum_face % 2) == 1;
            const double surf_coord = illum_is_max
                ? mesh_space_->mech_bbox_max[static_cast<size_t>(illum_axis)]
                : mesh_space_->mech_bbox_min[static_cast<size_t>(illum_axis)];
            const double zeta = (d.optical_absorption_depth_m > 0.0)
                ? d.optical_absorption_depth_m
                : std::numeric_limits<double>::infinity();

            // Peak thermoelastic stress magnitude: use amplitude_pa if non-zero, else fluence-scaled surrogate.
            Vec3 peak_diag = d.amplitude_pa;
            if (peak_diag[0] == 0.0 && peak_diag[1] == 0.0 && peak_diag[2] == 0.0 &&
                d.fluence_j_m2 > 0.0 && d.optical_absorption_depth_m > 0.0) {
                // Thermoelastic Gruneisen surrogate: p_th ~ Gamma * F / zeta (Gamma ~ 1.0)
                const double p0 = d.fluence_j_m2 / d.optical_absorption_depth_m;
                peak_diag = {p0, p0, p0};
            }

            mfem::Array<int> vdofs;
            mfem::DenseMatrix dshape_ref;
            mfem::DenseMatrix dshape_phys;
            for (int e = 0; e < sub.GetNE(); ++e) {
                if (d.region_marker != 0u &&
                    static_cast<uint32_t>(sub.GetAttribute(e)) != d.region_marker) {
                    continue;
                }
                const mfem::FiniteElement &fe = *fespace.GetFE(e);
                mfem::ElementTransformation &tr = *sub.GetElementTransformation(e);
                get_element_interleaved_vdofs(fespace, e, vdofs);
                const int nd = fe.GetDof();
                dshape_ref.SetSize(nd, 3);
                dshape_phys.SetSize(nd, 3);
                const mfem::IntegrationRule &ir =
                    mfem::IntRules.Get(fe.GetGeomType(), 2 * fe.GetOrder() + 2);

                for (int q = 0; q < ir.GetNPoints(); ++q) {
                    const mfem::IntegrationPoint &ip = ir.IntPoint(q);
                    tr.SetIntPoint(&ip);
                    tr.Transform(ip, x_phys);
                    const double depth = std::max(
                        0.0,
                        illum_is_max
                            ? (surf_coord - x_phys(illum_axis))
                            : (x_phys(illum_axis) - surf_coord));
                    double spatial = std::isfinite(zeta) ? std::exp(-depth / zeta) : 1.0;
                    if (d.spot_sigma_m > 0.0) {
                        double r2 = 0.0;
                        for (int a = 0; a < 3; ++a) {
                            if (a == illum_axis) {
                                continue;
                            }
                            const double diff = x_phys(a) - d.spot_center_m[static_cast<size_t>(a)];
                            r2 += diff * diff;
                        }
                        spatial *= std::exp(-0.5 * r2 / (d.spot_sigma_m * d.spot_sigma_m));
                    }
                    const double fac = temporal * spatial;
                    if (fac == 0.0) {
                        continue;
                    }
                    fe.CalcDShape(ip, dshape_ref);
                    mfem::Mult(dshape_ref, tr.InverseJacobian(), dshape_phys);
                    const double w = ip.weight * tr.Weight() * fac;
                    // sigma_laser = -diag(peak_diag), so -B^T sigma_laser = +diag(peak_diag) * dN/dx_c
                    for (int a = 0; a < nd; ++a) {
                        for (int c = 0; c < 3; ++c) {
                            const int gi = (vdofs[3 * a + c] >= 0)
                                ? vdofs[3 * a + c]
                                : (-1 - vdofs[3 * a + c]);
                            const double si = (vdofs[3 * a + c] >= 0) ? 1.0 : -1.0;
                            in_out_f_ext(gi) += si * w * peak_diag[static_cast<size_t>(c)] * dshape_phys(a, c);
                        }
                    }
                }
            }
        }
    }
    return true;
}

namespace {

// Largest eigenvalue of the Cartesian Christoffel matrix C_iajb/rho.
double fastest_normal_speed(const ElasticRegionMaterial &mat, int axis)
{
    constexpr int voigt[3][3] = {{0,5,4}, {5,1,3}, {4,3,2}};
    Mat3 a{};
    for (int i = 0; i < 3; ++i)
        for (int j = 0; j < 3; ++j)
            a[i][j] = mat.c_lab[voigt[i][axis]][voigt[j][axis]] / mat.density_kg_m3;
    const double mean = (a[0][0] + a[1][1] + a[2][2]) / 3.0;
    for (int i = 0; i < 3; ++i) a[i][i] -= mean;
    double sum = 0.0;
    for (const auto &row : a) for (double value : row) sum += value * value;
    const double scale = std::sqrt(sum / 6.0);
    if (scale == 0.0) return std::sqrt(mean);
    for (auto &row : a) for (double &value : row) value /= scale;
    const double det = a[0][0] * (a[1][1]*a[2][2] - a[1][2]*a[2][1])
                     - a[0][1] * (a[1][0]*a[2][2] - a[1][2]*a[2][0])
                     + a[0][2] * (a[1][0]*a[2][1] - a[1][1]*a[2][0]);
    const double phi = std::acos(std::clamp(det * 0.5, -1.0, 1.0)) / 3.0;
    return std::sqrt(mean + 2.0 * scale * std::cos(phi));
}

} // namespace

bool resolve_ade_cfs_pml(const MechanicalSubMeshSpace &space,
    const std::vector<ElasticRegionMaterial> &materials,
    const std::vector<fullmag_fem_mech_bc_desc_v1> &bcs, AdeCfsPmlConfig &config, std::string &error)
{
    config = {};
    for (const auto &bc : bcs) {
        if (bc.bc_kind != kFemMechBcAdeCfsPml) continue;
        const uint32_t owner = bc.facet_marker >> 16;
        const auto mask = bc.facet_marker & 0x7fu;
        const auto facets = space.match_boundary_facets(mask, owner);
        if (facets.empty() || !(bc.pml_width_m > 0) || !std::isfinite(bc.pml_width_m) ||
            !(bc.pml_target_reflection > 0 && bc.pml_target_reflection < 1) ||
            !(bc.pml_f0_hz >= 0) || !std::isfinite(bc.pml_f0_hz)) {
            error = "fem_ade_cfs_pml_invalid_layer: empty surface or invalid width, reflection or frequency";
            return false;
        }
        uint32_t faces = mask & 0x3fu;
        if (mask & 0x40u) {
            faces = 0;
            for (int idx : facets) {
                const auto &facet = space.boundary_facets[idx];
                const auto &cardinal = owner ? facet.region_face_mask : facet.global_face_mask;
                bool aligned = false;
                for (int f = 0; f < 6; ++f) if (cardinal[f]) {
                    faces |= 1u << f;
                    aligned = true;
                }
                if (!aligned) {
                    error = "fem_ade_cfs_pml_requires_cartesian_face: exterior includes a non-Cartesian facet";
                    return false;
                }
            }
        }
        const Vec3 &lo = owner ? space.region_bbox_min.at(owner) : space.mech_bbox_min;
        const Vec3 &hi = owner ? space.region_bbox_max.at(owner) : space.mech_bbox_max;
        for (int f = 0; f < 6; ++f) {
            if (!(faces & (1u << f))) continue;
            const int axis = f / 2;
            if (space.match_boundary_facets(1u << f, owner).empty()) {
                error = "fem_ade_cfs_pml_invalid_layer: selected Cartesian face has no exposed facets";
                return false;
            }
            const double plane = f % 2 ? hi[axis] : lo[axis];
            config.surfaces.push_back({owner, f, {}});
            for (const auto &mat : materials) {
                if (owner && owner != mat.element_marker) continue;
                const auto lower = space.region_bbox_min.find(mat.element_marker);
                if (lower == space.region_bbox_min.end()) continue;
                const auto &rlo = lower->second;
                const auto &rhi = space.region_bbox_max.at(mat.element_marker);
                const double nearest = f % 2 ? plane - rhi[axis] : rlo[axis] - plane;
                if (nearest >= bc.pml_width_m) continue;
                AdeCfsPmlLayer layer{};
                layer.region_marker = mat.element_marker;
                layer.face_mask = 1u << f;
                layer.plane_m = plane;
                layer.thickness_m = bc.pml_width_m;
                layer.d_max_per_s = -2.0 * fastest_normal_speed(mat, axis) *
                                    std::log(bc.pml_target_reflection) / layer.thickness_m;
                layer.alpha_cfs_max_per_s = bc.pml_f0_hz > 0
                    ? 2.0 * kPi * bc.pml_f0_hz : 0.05 * layer.d_max_per_s;
                const auto same_profile = [&](const auto &b) {
                    return b.region_marker == layer.region_marker && b.face_mask == layer.face_mask &&
                        b.plane_m == plane && b.thickness_m == layer.thickness_m &&
                        b.d_max_per_s == layer.d_max_per_s && b.alpha_cfs_max_per_s == layer.alpha_cfs_max_per_s;
                };
                const auto existing = std::find_if(config.layers.begin(), config.layers.end(), same_profile);
                const auto index = static_cast<std::size_t>(existing - config.layers.begin());
                if (existing == config.layers.end()) config.layers.push_back(layer);
                config.surfaces.back().profile_indices.push_back(index);
            }
        }
    }
    config.enabled = !config.surfaces.empty();
    return true;
}

bool AdeCfsPmlState::eval_profile(uint32_t marker, const Vec3 &x, PmlProfilePoint &p,
                                  std::vector<uint8_t> &sampled, std::string &error) const
{
    for (std::size_t i = 0; i < config_.layers.size(); ++i) {
        const auto &layer = config_.layers[i];
        if (layer.region_marker && layer.region_marker != marker) continue;
        for (int face = 0; face < 6; ++face) {
            if (!(layer.face_mask & (1u << face))) continue;
            const int axis = face / 2;
            const double dist = face % 2 ? layer.plane_m - x[axis] : x[axis] - layer.plane_m;
            if (dist >= layer.thickness_m) continue;
            if (p.active) {
                error = "fem_ade_cfs_pml_overlapping_stretches: the uniaxial CFS inertia supports one profile per material point";
                return false;
            }
            const double xi = std::clamp(1.0 - dist / layer.thickness_m, 0.0, 1.0);
            const double power = std::pow(xi, layer.polynomial_order);
            p.d[axis] = layer.d_max_per_s * power;
            p.kappa[axis] = 1.0 + (layer.kappa_max - 1.0) * power;
            p.alpha[axis] = layer.alpha_cfs_max_per_s * (1.0 - xi);
            p.active = true;
            sampled[i] = 1u;
        }
    }
    return true;
}

bool AdeCfsPmlState::initialize(
    const MechanicalSubMeshSpace &mesh_space,
    const FemElasticOperators &ops,
    const AdeCfsPmlConfig &config,
    std::string &error)
{
    error.clear();
    mesh_space_ = &mesh_space;
    ops_ = &ops;
    config_ = config;
    pml_elems_.clear();
    psi_q_.clear();

    p_v_.SetSize(0);
    if (!config.enabled) return true;
    if (config_.layers.empty() && config_.surfaces.empty()) {
        if (!(config.thickness_m > 0) || !config.face_mask) {
            error = "fem_ade_cfs_pml_invalid_layer: missing width or faces";
            return false;
        }
        // A homogeneous native profile uses the global bounds for every selected face.
        for (int face = 0; face < 6; ++face) {
            if (!(config.face_mask & (1u << face))) continue;
            AdeCfsPmlLayer layer = config;
            layer.region_marker = 0u;
            layer.face_mask = 1u << face;
            layer.plane_m = face % 2 ? mesh_space.mech_bbox_max[face/2] : mesh_space.mech_bbox_min[face/2];
            config_.surfaces.push_back({0u, face, {config_.layers.size()}});
            config_.layers.push_back(layer);
        }
    }
    std::vector<uint8_t> sampled(config_.layers.size(), 0u);

    mfem::Mesh &sub = *mesh_space.submesh;
    const mfem::FiniteElementSpace &fespace = ops.u_fespace();
    mfem::Vector x_phys(3);

    int total_q = 0;
    for (int e = 0; e < sub.GetNE(); ++e) {
        const mfem::FiniteElement &fe = *fespace.GetFE(e);
        mfem::ElementTransformation &tr = *sub.GetElementTransformation(e);
        const mfem::IntegrationRule &ir = mfem::IntRules.Get(fe.GetGeomType(), 2 * fe.GetOrder() + tr.OrderW());

        bool elem_active = false;
        std::vector<PmlProfilePoint> q_profs(static_cast<size_t>(ir.GetNPoints()));
        for (int q = 0; q < ir.GetNPoints(); ++q) {
            const mfem::IntegrationPoint &ip = ir.IntPoint(q);
            tr.SetIntPoint(&ip);
            tr.Transform(ip, x_phys);
            if (!eval_profile(sub.GetAttribute(e), {x_phys(0), x_phys(1), x_phys(2)},
                              q_profs[static_cast<size_t>(q)], sampled, error)) return false;
            if (q_profs[static_cast<size_t>(q)].active) {
                elem_active = true;
            }
        }
        if (elem_active) {
            // MFEM stores the three memory-velocity components in one int-sized Vector.
            if (ir.GetNPoints() > std::numeric_limits<int>::max() / 3 - total_q) {
                error = "fem_ade_cfs_pml_index_overflow: quadrature state exceeds the MFEM vector size";
                pml_elems_.clear();
                return false;
            }
            PmlElemRecord rec{};
            rec.elem_idx = e;
            rec.q_offset = total_q;
            rec.n_q = ir.GetNPoints();
            rec.q_profiles = std::move(q_profs);
            total_q += ir.GetNPoints();
            pml_elems_.push_back(std::move(rec));
        }
    }
    constexpr const char *face_names[] = {"x-", "x+", "y-", "y+", "z-", "z+"};
    for (const auto &surface : config_.surfaces) {
        const auto &indices = surface.profile_indices;
        if (std::none_of(indices.begin(), indices.end(), [&](std::size_t i) { return sampled[i]; })) {
            error = std::string("fem_ade_cfs_pml_unresolved_width: no quadrature point on ") +
                    face_names[surface.face] + " (owner " + std::to_string(surface.owner_marker) + ")";
            pml_elems_.clear();
            return false;
        }
    }
    psi_q_.assign(static_cast<size_t>(total_q), {0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0});

    p_v_.SetSize(3 * total_q);
    p_v_ = 0.0;
    if (total_q == 0) {
        error = "fem_ade_cfs_pml_unresolved_width: no quadrature point in the requested layer";
        return false;
    }
    return true;
}

bool AdeCfsPmlState::assemble_pml_mass_and_damping_corrections(
    mfem::SparseMatrix &mass_mat,
    mfem::SparseMatrix &damp_mat,
    mfem::Vector &lumped_mass,
    mfem::Vector &lumped_damping,
    std::string &error) const
{
    error.clear();
    if (!is_enabled()) {
        return true;
    }

    mfem::Mesh &sub = *mesh_space_->submesh;
    const mfem::FiniteElementSpace &fespace = ops_->u_fespace();
    const int n_vdofs = fespace.GetVSize();
    mfem::SparseMatrix dm_mat(n_vdofs, n_vdofs);
    mfem::SparseMatrix dd_mat(n_vdofs, n_vdofs);
    mfem::Array<int> vdofs;
    mfem::Vector shape;

    for (const auto &rec : pml_elems_) {
        const ElasticRegionMaterial *mat = ops_->material_for_element(rec.elem_idx);
        if (mat == nullptr) {
            continue;
        }
        const mfem::FiniteElement &fe = *fespace.GetFE(rec.elem_idx);
        mfem::ElementTransformation &tr = *sub.GetElementTransformation(rec.elem_idx);
        get_element_interleaved_vdofs(fespace, rec.elem_idx, vdofs);
        const int nd = fe.GetDof();
        shape.SetSize(nd);
        const mfem::IntegrationRule &ir = mfem::IntRules.Get(fe.GetGeomType(), 2 * fe.GetOrder() + tr.OrderW());

        // Accumulate scalar per-element mass/damping corrections so p_u = 2 uses positive HRZ lumping!
        mfem::DenseMatrix dme_s(nd, nd);
        mfem::DenseMatrix dde_s(nd, nd);
        dme_s = 0.0;
        dde_s = 0.0;
        double elem_dm_total = 0.0;
        double elem_dd_total = 0.0;

        for (int q = 0; q < rec.n_q; ++q) {
            const auto &prof = rec.q_profiles[static_cast<size_t>(q)];
            if (!prof.active) {
                continue;
            }
            const mfem::IntegrationPoint &ip = ir.IntPoint(q);
            tr.SetIntPoint(&ip);
            fe.CalcShape(ip, shape);
            const double w_rho = ip.weight * tr.Weight() * mat->density_kg_m3;
            const double kappa_prod = prof.kappa[0] * prof.kappa[1] * prof.kappa[2];
            const double delta_kappa = kappa_prod - 1.0;
            const double d_eff =
                prof.d[0] * prof.kappa[1] * prof.kappa[2] +
                prof.d[1] * prof.kappa[0] * prof.kappa[2] +
                prof.d[2] * prof.kappa[0] * prof.kappa[1];

            elem_dm_total += w_rho * delta_kappa;
            elem_dd_total += w_rho * d_eff;

            for (int a = 0; a < nd; ++a) {
                for (int b = 0; b < nd; ++b) {
                    const double sab = shape(a) * shape(b);
                    const double dm = w_rho * delta_kappa * sab;
                    const double dd = w_rho * d_eff * sab;
                    dme_s(a, b) += dm;
                    dde_s(a, b) += dd;
                    for (int c = 0; c < 3; ++c) {
                        const int gi = (vdofs[3 * a + c] >= 0) ? vdofs[3 * a + c] : (-1 - vdofs[3 * a + c]);
                        const int gj = (vdofs[3 * b + c] >= 0) ? vdofs[3 * b + c] : (-1 - vdofs[3 * b + c]);
                        if (dm != 0.0) {
                            dm_mat.Add(gi, gj, dm);
                        }
                        if (dd != 0.0) {
                            dd_mat.Add(gi, gj, dd);
                        }
                    }
                }
            }
        }

        if (mesh_space_->fe_order == 1) {
            for (int a = 0; a < nd; ++a) {
                double row_m = 0.0;
                double row_d = 0.0;
                for (int b = 0; b < nd; ++b) {
                    row_m += dme_s(a, b);
                    row_d += dde_s(a, b);
                }
                for (int c = 0; c < 3; ++c) {
                    const int gi = (vdofs[3 * a + c] >= 0) ? vdofs[3 * a + c] : (-1 - vdofs[3 * a + c]);
                    lumped_mass(gi) += row_m;
                    lumped_damping(gi) += row_d;
                }
            }
        } else {
            // Positive HRZ lumping for p_u >= 2 (guarantees non-negative lumped mass & damping on Tet10/Hex27!).
            double dm_diag_sum = 0.0;
            double dd_diag_sum = 0.0;
            for (int a = 0; a < nd; ++a) {
                dm_diag_sum += dme_s(a, a);
                dd_diag_sum += dde_s(a, a);
            }
            const double scale_m = (dm_diag_sum > 0.0) ? (elem_dm_total / dm_diag_sum) : 0.0;
            const double scale_d = (dd_diag_sum > 0.0) ? (elem_dd_total / dd_diag_sum) : 0.0;
            for (int a = 0; a < nd; ++a) {
                const double lm = dme_s(a, a) * scale_m;
                const double ld = dde_s(a, a) * scale_d;
                for (int c = 0; c < 3; ++c) {
                    const int gi = (vdofs[3 * a + c] >= 0) ? vdofs[3 * a + c] : (-1 - vdofs[3 * a + c]);
                    lumped_mass(gi) += lm;
                    lumped_damping(gi) += ld;
                }
            }
        }
    }
    dm_mat.Finalize();
    dd_mat.Finalize();
    mass_mat.Finalize();
    damp_mat.Finalize();
    std::unique_ptr<mfem::SparseMatrix> merged_m(mfem::Add(mass_mat, dm_mat));
    std::unique_ptr<mfem::SparseMatrix> merged_d(mfem::Add(damp_mat, dd_mat));
    mass_mat.Swap(*merged_m);
    damp_mat.Swap(*merged_d);
    return true;
}

void AdeCfsPmlState::add_pml_rhs_correction(
    const mfem::Vector &u_mech,
    mfem::Vector &in_out_rhs) const
{
    if (!is_enabled()) {
        return;
    }

    mfem::Mesh &sub = *mesh_space_->submesh;
    const mfem::FiniteElementSpace &fespace = ops_->u_fespace();
    mfem::Array<int> vdofs;
    mfem::DenseMatrix dshape_ref;
    mfem::DenseMatrix dshape_phys;
    mfem::Vector shape;

    for (const auto &rec : pml_elems_) {
        const ElasticRegionMaterial *mat = ops_->material_for_element(rec.elem_idx);
        if (mat == nullptr) {
            continue;
        }
        const mfem::FiniteElement &fe = *fespace.GetFE(rec.elem_idx);
        mfem::ElementTransformation &tr = *sub.GetElementTransformation(rec.elem_idx);
        get_element_interleaved_vdofs(fespace, rec.elem_idx, vdofs);
        const int nd = fe.GetDof();
        const int n_el_dofs = 3 * nd;
        shape.SetSize(nd);
        dshape_ref.SetSize(nd, 3);
        dshape_phys.SetSize(nd, 3);

        std::vector<double> u_loc(static_cast<size_t>(n_el_dofs), 0.0);
        for (int i = 0; i < n_el_dofs; ++i) {
            const int gi = (vdofs[i] >= 0) ? vdofs[i] : (-1 - vdofs[i]);
            const double si = (vdofs[i] >= 0) ? 1.0 : -1.0;
            u_loc[static_cast<size_t>(i)] = si * u_mech(gi);
        }

        const mfem::IntegrationRule &ir = mfem::IntRules.Get(fe.GetGeomType(), 2 * fe.GetOrder() + tr.OrderW());
        for (int q = 0; q < rec.n_q; ++q) {
            const auto &prof = rec.q_profiles[static_cast<size_t>(q)];
            if (!prof.active) {
                continue;
            }
            const mfem::IntegrationPoint &ip = ir.IntPoint(q);
            tr.SetIntPoint(&ip);
            fe.CalcShape(ip, shape);
            fe.CalcDShape(ip, dshape_ref);
            mfem::Mult(dshape_ref, tr.InverseJacobian(), dshape_phys);
            const double w = ip.weight * tr.Weight();

            // Compute raw gradient G_ij = du_i/dx_j and stretched gradient G_tilde_ij = (1/kappa_j)*G_ij + psi_ij.
            double g_raw[3][3] = {};
            for (int a = 0; a < nd; ++a) {
                for (int i = 0; i < 3; ++i) {
                    const double uai = u_loc[static_cast<size_t>(3 * a + i)];
                    for (int j = 0; j < 3; ++j) {
                        g_raw[i][j] += uai * dshape_phys(a, j);
                    }
                }
            }
            const auto &psi = psi_q_[static_cast<size_t>(rec.q_offset + q)];
            double dg[3][3] = {};
            for (int i = 0; i < 3; ++i) {
                for (int j = 0; j < 3; ++j) {
                    const double inv_k = 1.0 / prof.kappa[static_cast<size_t>(j)];
                    dg[i][j] = (inv_k - 1.0) * g_raw[i][j] + psi[static_cast<size_t>(3 * i + j)];
                }
            }
            // Delta strain in Voigt form = eps_tilde - eps_raw.
            const Vec6 deps{
                dg[0][0],
                dg[1][1],
                dg[2][2],
                dg[1][2] + dg[2][1],
                dg[0][2] + dg[2][0],
                dg[0][1] + dg[1][0],
            };
            Vec6 dsig{};
            for (int r = 0; r < 6; ++r) {
                double s = 0.0;
                for (int k = 0; k < 6; ++k) {
                    s += mat->c_lab[r][k] * deps[static_cast<size_t>(k)];
                }
                dsig[static_cast<size_t>(r)] = s;
            }
            // Since global K already subtracts B^T sigma_raw, add -int B^T (sigma_tilde - sigma_raw) dV to RHS!
            for (int a = 0; a < nd; ++a) {
                const double gx = dshape_phys(a, 0);
                const double gy = dshape_phys(a, 1);
                const double gz = dshape_phys(a, 2);
                const double fx = -(gx * dsig[0] + gy * dsig[5] + gz * dsig[4]);
                const double fy = -(gy * dsig[1] + gx * dsig[5] + gz * dsig[3]);
                const double fz = -(gz * dsig[2] + gy * dsig[3] + gx * dsig[4]);
                const double f3[3] = {fx, fy, fz};
                for (int c = 0; c < 3; ++c) {
                    const int gi = (vdofs[3 * a + c] >= 0) ? vdofs[3 * a + c] : (-1 - vdofs[3 * a + c]);
                    const double si = (vdofs[3 * a + c] >= 0) ? 1.0 : -1.0;
                    in_out_rhs(gi) += si * w * f3[c];
                }
            }

            // CFS inertia memory restoration term: +int (d_a * alpha_a) * rho * p_v * N_a dV
            const double da_sum =
                prof.d[0] * prof.alpha[0] + prof.d[1] * prof.alpha[1] + prof.d[2] * prof.alpha[2];
            if (da_sum > 0.0) {
                const double *pv_q = p_v_.GetData() + 3 * (rec.q_offset + q);
                const double w_mem = w * mat->density_kg_m3 * da_sum;
                for (int a = 0; a < nd; ++a) {
                    const double wa = w_mem * shape(a);
                    for (int c = 0; c < 3; ++c) {
                        const int gi = (vdofs[3 * a + c] >= 0) ? vdofs[3 * a + c] : (-1 - vdofs[3 * a + c]);
                        const double si = (vdofs[3 * a + c] >= 0) ? 1.0 : -1.0;
                        in_out_rhs(gi) += si * wa * pv_q[static_cast<size_t>(c)];
                    }
                }
            }
        }
    }
}

void AdeCfsPmlState::advance_memory(
    const mfem::Vector &u_prev,
    const mfem::Vector &u_curr,
    const mfem::Vector &v_prev,
    const mfem::Vector &v_curr,
    double dt_s)
{
    if (!is_enabled() || !(dt_s > 0.0)) {
        return;
    }

    mfem::Mesh &sub = *mesh_space_->submesh;
    const mfem::FiniteElementSpace &fespace = ops_->u_fespace();
    mfem::Array<int> vdofs;
    mfem::DenseMatrix dshape_ref;
    mfem::DenseMatrix dshape_phys;

    mfem::Vector shape;
    // 1. Exact exponential integrator for psi_ij at PML quadrature points:
    //    d(psi_ij)/dt + gamma_j * psi_ij = -(d_j / kappa_j^2) * g_mid_ij,  gamma_j = alpha_j + d_j / kappa_j.
    for (const auto &rec : pml_elems_) {
        const mfem::FiniteElement &fe = *fespace.GetFE(rec.elem_idx);
        mfem::ElementTransformation &tr = *sub.GetElementTransformation(rec.elem_idx);
        get_element_interleaved_vdofs(fespace, rec.elem_idx, vdofs);
        const int nd = fe.GetDof();
        const int n_el_dofs = 3 * nd;
        dshape_ref.SetSize(nd, 3);
        dshape_phys.SetSize(nd, 3);
        shape.SetSize(nd);

        std::vector<double> u_mid(static_cast<size_t>(n_el_dofs), 0.0);
        for (int i = 0; i < n_el_dofs; ++i) {
            const int gi = (vdofs[i] >= 0) ? vdofs[i] : (-1 - vdofs[i]);
            const double si = (vdofs[i] >= 0) ? 1.0 : -1.0;
            u_mid[static_cast<size_t>(i)] = 0.5 * si * (u_prev(gi) + u_curr(gi));
        }

        const mfem::IntegrationRule &ir = mfem::IntRules.Get(fe.GetGeomType(), 2 * fe.GetOrder() + tr.OrderW());
        for (int q = 0; q < rec.n_q; ++q) {
            const auto &prof = rec.q_profiles[static_cast<size_t>(q)];
            if (!prof.active) {
                continue;
            }
            const mfem::IntegrationPoint &ip = ir.IntPoint(q);
            tr.SetIntPoint(&ip);
            fe.CalcDShape(ip, dshape_ref);
            mfem::Mult(dshape_ref, tr.InverseJacobian(), dshape_phys);

            double g_mid[3][3] = {};
            for (int a = 0; a < nd; ++a) {
                for (int i = 0; i < 3; ++i) {
                    const double uai = u_mid[static_cast<size_t>(3 * a + i)];
                    for (int j = 0; j < 3; ++j) {
                        g_mid[i][j] += uai * dshape_phys(a, j);
                    }
                }
            }

            auto &psi = psi_q_[static_cast<size_t>(rec.q_offset + q)];
            for (int j = 0; j < 3; ++j) {
                const double dj = prof.d[static_cast<size_t>(j)];
                if (dj <= 0.0) {
                    continue;
                }
                const double kj = prof.kappa[static_cast<size_t>(j)];
                const double aj = prof.alpha[static_cast<size_t>(j)];
                const double gamma = aj + dj / kj;
                const double exp_m = std::exp(-gamma * dt_s);
                const double phi1 = -std::expm1(-gamma * dt_s) / gamma;
                const double coeff = -(dj / (kj * kj)) * phi1;
                fe.CalcShape(ip, shape);
                const double alpha_dt = aj * dt_s;
                const double integration = aj > 0 ? -std::expm1(-alpha_dt) / aj : dt_s;
                for (int i = 0; i < 3; ++i) {
                    double velocity = 0.0;
                    for (int a = 0; a < nd; ++a) {
                        const int v = vdofs[3*a+i];
                        const int id = v >= 0 ? v : -1-v;
                        velocity += shape(a) * (v >= 0 ? 0.5 : -0.5) * (v_prev(id) + v_curr(id));
                    }
                    double &pv = p_v_(3 * (rec.q_offset + q) + i);
                    pv = std::exp(-alpha_dt) * pv + integration * velocity;
                    double &pij = psi[static_cast<size_t>(3 * i + j)];
                    pij = exp_m * pij + coeff * g_mid[i][j];
                }
            }
        }
    }


}

void AdeCfsPmlState::reset() {
    for (auto &arr : psi_q_) {
        arr.fill(0.0);
    }
    p_v_ = 0.0;
}

AdeCfsPmlState::Backup AdeCfsPmlState::save_state() const {
    Backup b{};
    b.psi_q = psi_q_;
    b.p_v = p_v_;
    return b;
}

void AdeCfsPmlState::restore_state(const Backup &backup) {
    psi_q_ = backup.psi_q;
    p_v_ = backup.p_v;
}

bool QuadratureFdtLangevin::initialize(
    const MechanicalSubMeshSpace &mesh_space,
    const FemElasticOperators &ops,
    double temperature_k,
    uint64_t rng_seed,
    std::string &error)
{
    error.clear();
    if (!std::isfinite(temperature_k) || temperature_k < 0.0) {
        error = "QuadratureFdtLangevin temperature_k must be finite and non-negative";
        return false;
    }
    mesh_space_ = &mesh_space;
    ops_ = &ops;
    temperature_k_ = temperature_k;
    rng_state_ = (rng_seed != 0u) ? rng_seed : 0x9e3779b97f4a7c15ull;
    has_spare_ = false;
    spare_normal_ = 0.0;
    kv_sqrt_by_marker_.clear();

    for (const auto &kv : ops.materials_by_marker()) {
        if (kv.second.has_kelvin_voigt) {
            Mat6 l_eta{};
            if (!compute_psd_sqrt_6x6(kv.second.eta_lab, l_eta)) {
                error = "QuadratureFdtLangevin: Kelvin-Voigt viscosity is not PSD";
                return false;
            }
            kv_sqrt_by_marker_[kv.first] = l_eta;
        }
    }
    return true;
}

double QuadratureFdtLangevin::next_normal() {
    if (has_spare_) {
        has_spare_ = false;
        return spare_normal_;
    }
    const double u1 = u64_to_unit_open(splitmix64_next(rng_state_));
    const double u2 = u64_to_unit_open(splitmix64_next(rng_state_));
    const double r = std::sqrt(-2.0 * std::log(u1));
    const double theta = 2.0 * kPi * u2;
    spare_normal_ = r * std::sin(theta);
    has_spare_ = true;
    return r * std::cos(theta);
}

void QuadratureFdtLangevin::sample_thermal_force(
    double dt_s,
    mfem::Vector &out_f_th)
{
    if (!ops_) {
        return;
    }
    out_f_th.SetSize(ops_->n_vdofs());
    out_f_th = 0.0;
    if (!is_enabled() || !(dt_s > 0.0)) {
        return;
    }

    mfem::Mesh &sub = *mesh_space_->submesh;
    const mfem::FiniteElementSpace &fespace = ops_->u_fespace();
    const double two_kbt_over_dt = (2.0 * kBoltzmann * temperature_k_) / dt_s;

    const double sqrt_two_kbt_over_dt = std::sqrt(two_kbt_over_dt);
    mfem::Array<int> vdofs;
    mfem::Vector shape;
    std::vector<double> kv_fe_loc;
    auto sample_normal = [this]() -> double { return this->next_normal(); };

    for (int e = 0; e < sub.GetNE(); ++e) {
        const ElasticRegionMaterial *mat = ops_->material_for_element(e);
        if (mat == nullptr) {
            continue;
        }
        const bool do_mass = (mat->eta_m_per_s > 0.0);
        const bool do_kv = mat->has_kelvin_voigt;
        if (!do_mass && !do_kv) {
            continue;
        }

        if (do_mass) {
            const mfem::FiniteElement &fe = *fespace.GetFE(e);
            mfem::ElementTransformation &tr = *sub.GetElementTransformation(e);
            get_element_interleaved_vdofs(fespace, e, vdofs);
            const int nd = fe.GetDof();
            shape.SetSize(nd);
            const mfem::IntegrationRule &ir = mfem::IntRules.Get(fe.GetGeomType(), 2 * fe.GetOrder());

            for (int q = 0; q < ir.GetNPoints(); ++q) {
                const mfem::IntegrationPoint &ip = ir.IntPoint(q);
                tr.SetIntPoint(&ip);
                const double w = ip.weight * tr.Weight();
                fe.CalcShape(ip, shape);
                // f_a += N_a(x_q) * sqrt(2 k_B T w_q eta_m rho / dt) * xi_q
                // => Cov(dt * f) = sum_q (2 k_B T dt w_q eta_m rho) N_q N_q^T = 2 k_B T dt (eta_m M_consistent)!
                const double amp = std::sqrt(two_kbt_over_dt * w * mat->eta_m_per_s * mat->density_kg_m3);
                const double xi[3] = {next_normal() * amp, next_normal() * amp, next_normal() * amp};
                for (int a = 0; a < nd; ++a) {
                    const double sa = shape(a);
                    for (int c = 0; c < 3; ++c) {
                        const int gi = (vdofs[3 * a + c] >= 0)
                            ? vdofs[3 * a + c]
                            : (-1 - vdofs[3 * a + c]);
                        const double si = (vdofs[3 * a + c] >= 0) ? 1.0 : -1.0;
                        out_f_th(gi) += si * sa * xi[c];
                    }
                }
            }
        }

        if (do_kv) {
            auto it = kv_sqrt_by_marker_.find(mat->element_marker);
            if (it != kv_sqrt_by_marker_.end()) {
                // Exact strain-operator parity with assemble_base_matrices:
                // MITC6/ANS+EAS-1 with exact Schur projection on Prism6, B-bar on Tet10/Hex8, or standard B!
                if (ops_->sample_element_kv_fdt_force(
                        e, it->second, sqrt_two_kbt_over_dt, sample_normal, vdofs, kv_fe_loc)) {
                    const int n_el = vdofs.Size();
                    for (int i = 0; i < n_el; ++i) {
                        const int gi = (vdofs[i] >= 0) ? vdofs[i] : (-1 - vdofs[i]);
                        const double si = (vdofs[i] >= 0) ? 1.0 : -1.0;
                        out_f_th(gi) += si * kv_fe_loc[static_cast<size_t>(i)];
                    }
                }
            }
        }
    }
}

#endif // FULLMAG_HAS_MFEM_STACK

} // namespace fullmag::fem
