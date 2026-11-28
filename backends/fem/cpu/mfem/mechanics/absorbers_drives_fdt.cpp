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
    const size_t idx0 = idx1 - 1u;
    const double t0 = times_s[idx0];
    const double t1 = times_s[idx1];
    const double denom = t1 - t0;
    const double alpha = (denom > 0.0) ? ((t_s - t0) / denom) : 0.0;
    out_val = (1.0 - alpha) * values[idx0] + alpha * values[idx1];
    return true;
}

bool AcousticDriveRuntimeSpec::from_abi(
    const fullmag_fem_acoustic_drive_desc_v1 &desc,
    AcousticDriveRuntimeSpec &out,
    std::string &error)
{
    error.clear();
    AcousticDriveRuntimeSpec spec{};
    spec.kind = desc.drive_kind;
    spec.face_selector_mask = desc.target_marker & 0x7fu;
    spec.region_marker = (desc.target_marker >> 16u) & 0xffffu;
    spec.amplitude_pa = {desc.geometry_params[0], desc.geometry_params[1], desc.geometry_params[2]};
    spec.k_vec_rad_m = {desc.geometry_params[3], desc.geometry_params[4], desc.geometry_params[5]};
    spec.optical_absorption_depth_m = desc.geometry_params[6];
    spec.spot_sigma_m = desc.geometry_params[7];
    spec.frequency_hz = desc.waveform_params[0];
    spec.phase_rad = desc.waveform_params[1];
    spec.fluence_j_m2 = desc.waveform_params[2];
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
    std::string &error)
{
    error.clear();
    mesh_space_ = &mesh_space;
    ops_ = &ops;
    drives_ = drives;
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
    if (drives_.empty()) {
        return true;
    }
    if (!mesh_space_ || !mesh_space_->submesh || !ops_) {
        error = "AcousticDriveAssembler not configured";
        return false;
    }

    mfem::Mesh &sub = *mesh_space_->submesh;
    const mfem::FiniteElementSpace &fespace = ops_->u_fespace();
    mfem::Vector x_phys(3);

    for (size_t di = 0; di < drives_.size(); ++di) {
        const auto &d = drives_[di];

        // Evaluate temporal envelope (including strict Extrapolation::Error for Tabulated).
        double env = 1.0;
        if (d.has_tabulated_envelope) {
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
            for (int be : bdr_list) {
                const mfem::FiniteElement &bfe = *fespace.GetBE(be);
                mfem::ElementTransformation &btr = *sub.GetBdrElementTransformation(be);
                get_bdr_element_interleaved_vdofs(fespace, be, bvdofs);
                const int bnd = bfe.GetDof();
                bshape.SetSize(bnd);
                const mfem::IntegrationRule &bir =
                    mfem::IntRules.Get(bfe.GetGeomType(), 2 * bfe.GetOrder() + 2);

                for (int q = 0; q < bir.GetNPoints(); ++q) {
                    const mfem::IntegrationPoint &ip = bir.IntPoint(q);
                    btr.SetIntPoint(&ip);
                    bfe.CalcShape(ip, bshape);
                    btr.Transform(ip, x_phys);
                    const double w = ip.weight * btr.Weight();

                    double carrier = 1.0;
                    if (d.kind == kFemAcousticDriveIdtSurface) {
                        const double kx =
                            d.k_vec_rad_m[0] * x_phys(0) +
                            d.k_vec_rad_m[1] * x_phys(1) +
                            d.k_vec_rad_m[2] * x_phys(2);
                        carrier = std::cos(kx - 2.0 * kPi * d.frequency_hz * t_s + d.phase_rad);
                    } else {
                        carrier = std::cos(2.0 * kPi * d.frequency_hz * t_s + d.phase_rad);
                    }
                    const double scale = env * carrier;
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
            //   sigma_laser(x, t) = -sigma_peak * H_smooth(t - t0) * exp(-depth / zeta_opt) * spot(x) * I_3
            // Weak-form force: f_drive = -int B^T sigma_laser dV = +int (div w) * p_th(x, t) dV!
            double temporal = 1.0;
            if (d.has_tabulated_envelope) {
                temporal = env;
            } else if (d.pulse_duration_s > 0.0) {
                // Smooth causal step 0.5 * (1 + erf((t - t0) / (sqrt(2) * tau)))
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

AdeCfsPmlState::PmlProfilePoint AdeCfsPmlState::eval_profile(const Vec3 &x_phys) const noexcept {
    PmlProfilePoint p{};
    if (!config_.enabled || config_.thickness_m <= 0.0 || config_.face_mask == 0u || !mesh_space_) {
        return p;
    }
    for (int f = 0; f < 6; ++f) {
        if ((config_.face_mask & (1u << f)) == 0u) {
            continue;
        }
        const int axis = f / 2;
        const bool is_max = (f % 2) == 1;
        const double dist_from_face = is_max
            ? (mesh_space_->mech_bbox_max[static_cast<size_t>(axis)] - x_phys[static_cast<size_t>(axis)])
            : (x_phys[static_cast<size_t>(axis)] - mesh_space_->mech_bbox_min[static_cast<size_t>(axis)]);
        if (dist_from_face < config_.thickness_m) {
            const double xi = std::clamp(1.0 - dist_from_face / config_.thickness_m, 0.0, 1.0);
            const double xi_p = std::pow(xi, config_.polynomial_order);
            p.d[static_cast<size_t>(axis)] =
                std::max(p.d[static_cast<size_t>(axis)], config_.d_max_per_s * xi_p);
            p.kappa[static_cast<size_t>(axis)] =
                std::max(p.kappa[static_cast<size_t>(axis)], 1.0 + (config_.kappa_max - 1.0) * xi_p);
            p.alpha[static_cast<size_t>(axis)] =
                std::max(p.alpha[static_cast<size_t>(axis)], config_.alpha_cfs_max_per_s * (1.0 - xi));
            p.active = true;
        }
    }
    return p;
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

    const int n_vdofs = ops.n_vdofs();
    p_v_.SetSize(n_vdofs);
    p_v_ = 0.0;
    dof_d_.assign(static_cast<size_t>(ops.n_scalar_dofs()), {0.0, 0.0, 0.0});
    dof_alpha_.assign(static_cast<size_t>(ops.n_scalar_dofs()), {0.0, 0.0, 0.0});

    if (!config.enabled || config.thickness_m <= 0.0 || config.face_mask == 0u) {
        return true;
    }

    mfem::Mesh &sub = *mesh_space.submesh;
    const mfem::FiniteElementSpace &fespace = ops.u_fespace();
    mfem::Vector x_phys(3);

    int total_q = 0;
    for (int e = 0; e < sub.GetNE(); ++e) {
        const mfem::FiniteElement &fe = *fespace.GetFE(e);
        mfem::ElementTransformation &tr = *sub.GetElementTransformation(e);
        const mfem::IntegrationRule &ir = mfem::IntRules.Get(fe.GetGeomType(), 2 * fe.GetOrder());

        bool elem_active = false;
        std::vector<PmlProfilePoint> q_profs(static_cast<size_t>(ir.GetNPoints()));
        for (int q = 0; q < ir.GetNPoints(); ++q) {
            const mfem::IntegrationPoint &ip = ir.IntPoint(q);
            tr.SetIntPoint(&ip);
            tr.Transform(ip, x_phys);
            q_profs[static_cast<size_t>(q)] = eval_profile({x_phys(0), x_phys(1), x_phys(2)});
            if (q_profs[static_cast<size_t>(q)].active) {
                elem_active = true;
            }
        }
        if (elem_active) {
            PmlElemRecord rec{};
            rec.elem_idx = e;
            rec.q_offset = total_q;
            rec.n_q = ir.GetNPoints();
            rec.q_profiles = std::move(q_profs);
            total_q += ir.GetNPoints();
            pml_elems_.push_back(std::move(rec));
        }
    }
    psi_q_.assign(static_cast<size_t>(total_q), {0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0});

    // Populate nodal PML profile for inertia memory ODE p_v.
    mfem::GridFunction node_coords(const_cast<mfem::FiniteElementSpace *>(&fespace));
    if (sub.GetNodes() == nullptr) {
        mfem::VectorFunctionCoefficient id_coeff(3, [](const mfem::Vector &x, mfem::Vector &y) {
            y = x;
        });
        node_coords.ProjectCoefficient(id_coeff);
    } else {
        sub.GetNodes(node_coords);
    }
    for (int s = 0; s < ops.n_scalar_dofs(); ++s) {
        const Vec3 p{
            node_coords(fespace.DofToVDof(s, 0)),
            node_coords(fespace.DofToVDof(s, 1)),
            node_coords(fespace.DofToVDof(s, 2)),
        };
        const PmlProfilePoint prof = eval_profile(p);
        dof_d_[static_cast<size_t>(s)] = prof.d;
        dof_alpha_[static_cast<size_t>(s)] = prof.alpha;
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
        const mfem::IntegrationRule &ir = mfem::IntRules.Get(fe.GetGeomType(), 2 * fe.GetOrder());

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

            for (int a = 0; a < nd; ++a) {
                for (int b = 0; b < nd; ++b) {
                    const double sab = shape(a) * shape(b);
                    const double dm = w_rho * delta_kappa * sab;
                    const double dd = w_rho * d_eff * sab;
                    for (int c = 0; c < 3; ++c) {
                        const int gi = (vdofs[3 * a + c] >= 0) ? vdofs[3 * a + c] : (-1 - vdofs[3 * a + c]);
                        const int gj = (vdofs[3 * b + c] >= 0) ? vdofs[3 * b + c] : (-1 - vdofs[3 * b + c]);
                        if (dm != 0.0) {
                            dm_mat.Add(gi, gj, dm);
                            lumped_mass(gi) += dm;
                        }
                        if (dd != 0.0) {
                            dd_mat.Add(gi, gj, dd);
                            lumped_damping(gi) += dd;
                        }
                    }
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
        std::vector<double> pv_loc(static_cast<size_t>(n_el_dofs), 0.0);
        for (int i = 0; i < n_el_dofs; ++i) {
            const int gi = (vdofs[i] >= 0) ? vdofs[i] : (-1 - vdofs[i]);
            const double si = (vdofs[i] >= 0) ? 1.0 : -1.0;
            u_loc[static_cast<size_t>(i)] = si * u_mech(gi);
            pv_loc[static_cast<size_t>(i)] = si * p_v_(gi);
        }

        const mfem::IntegrationRule &ir = mfem::IntRules.Get(fe.GetGeomType(), 2 * fe.GetOrder());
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
                Vec3 pv_q{0.0, 0.0, 0.0};
                for (int a = 0; a < nd; ++a) {
                    const double sa = shape(a);
                    for (int c = 0; c < 3; ++c) {
                        pv_q[static_cast<size_t>(c)] += sa * pv_loc[static_cast<size_t>(3 * a + c)];
                    }
                }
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

        std::vector<double> u_mid(static_cast<size_t>(n_el_dofs), 0.0);
        for (int i = 0; i < n_el_dofs; ++i) {
            const int gi = (vdofs[i] >= 0) ? vdofs[i] : (-1 - vdofs[i]);
            const double si = (vdofs[i] >= 0) ? 1.0 : -1.0;
            u_mid[static_cast<size_t>(i)] = 0.5 * si * (u_prev(gi) + u_curr(gi));
        }

        const mfem::IntegrationRule &ir = mfem::IntRules.Get(fe.GetGeomType(), 2 * fe.GetOrder());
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
                const double phi1 = (gamma * dt_s > 1e-8)
                    ? ((1.0 - exp_m) / gamma)
                    : (dt_s * (1.0 - 0.5 * gamma * dt_s));
                const double coeff = -(dj / (kj * kj)) * phi1;
                for (int i = 0; i < 3; ++i) {
                    double &pij = psi[static_cast<size_t>(3 * i + j)];
                    pij = exp_m * pij + coeff * g_mid[i][j];
                }
            }
        }
    }

    // 2. Exact exponential integrator for CFS inertia memory p_v:
    //    d(p_v)/dt + alpha_max * p_v = v_mid.
    for (int s = 0; s < ops_->n_scalar_dofs(); ++s) {
        const auto &al = dof_alpha_[static_cast<size_t>(s)];
        const double alpha_eff = std::max({al[0], al[1], al[2]});
        if (alpha_eff <= 0.0) {
            continue;
        }
        const double exp_m = std::exp(-alpha_eff * dt_s);
        const double phi1 = (alpha_eff * dt_s > 1e-8)
            ? ((1.0 - exp_m) / alpha_eff)
            : (dt_s * (1.0 - 0.5 * alpha_eff * dt_s));
        for (int c = 0; c < 3; ++c) {
            const int dof = fespace.DofToVDof(s, c);
            const double v_mid = 0.5 * (v_prev(dof) + v_curr(dof));
            p_v_(dof) = exp_m * p_v_(dof) + phi1 * v_mid;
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

    mfem::Array<int> vdofs;
    mfem::Vector shape;
    mfem::DenseMatrix dshape_ref;
    mfem::DenseMatrix dshape_phys;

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

        const mfem::FiniteElement &fe = *fespace.GetFE(e);
        mfem::ElementTransformation &tr = *sub.GetElementTransformation(e);
        get_element_interleaved_vdofs(fespace, e, vdofs);
        const int nd = fe.GetDof();
        shape.SetSize(nd);
        dshape_ref.SetSize(nd, 3);
        dshape_phys.SetSize(nd, 3);

        const mfem::IntegrationRule &ir = mfem::IntRules.Get(fe.GetGeomType(), 2 * fe.GetOrder());
        const Mat6 *l_eta_ptr = nullptr;
        if (do_kv) {
            auto it = kv_sqrt_by_marker_.find(mat->element_marker);
            if (it != kv_sqrt_by_marker_.end()) {
                l_eta_ptr = &it->second;
            }
        }

        for (int q = 0; q < ir.GetNPoints(); ++q) {
            const mfem::IntegrationPoint &ip = ir.IntPoint(q);
            tr.SetIntPoint(&ip);
            const double w = ip.weight * tr.Weight();

            if (do_mass) {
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

            if (do_kv && l_eta_ptr != nullptr) {
                fe.CalcDShape(ip, dshape_ref);
                mfem::Mult(dshape_ref, tr.InverseJacobian(), dshape_phys);
                const double amp = std::sqrt(two_kbt_over_dt * w);
                double z[6];
                for (int k = 0; k < 6; ++k) {
                    z[k] = next_normal() * amp;
                }
                double sig_th[6] = {};
                for (int r = 0; r < 6; ++r) {
                    double s = 0.0;
                    for (int k = 0; k < 6; ++k) {
                        s += (*l_eta_ptr)[r][k] * z[k];
                    }
                    sig_th[r] = s;
                }
                // f_a -= B_a^T * sig_th => Cov(dt * f) = 2 k_B T dt * K_eta!
                for (int a = 0; a < nd; ++a) {
                    const double gx = dshape_phys(a, 0);
                    const double gy = dshape_phys(a, 1);
                    const double gz = dshape_phys(a, 2);
                    const double f3[3] = {
                        -(gx * sig_th[0] + gy * sig_th[5] + gz * sig_th[4]),
                        -(gy * sig_th[1] + gx * sig_th[5] + gz * sig_th[3]),
                        -(gz * sig_th[2] + gy * sig_th[3] + gx * sig_th[4]),
                    };
                    for (int c = 0; c < 3; ++c) {
                        const int gi = (vdofs[3 * a + c] >= 0)
                            ? vdofs[3 * a + c]
                            : (-1 - vdofs[3 * a + c]);
                        const double si = (vdofs[3 * a + c] >= 0) ? 1.0 : -1.0;
                        out_f_th(gi) += si * f3[c];
                    }
                }
            }
        }
    }
}

#endif // FULLMAG_HAS_MFEM_STACK

} // namespace fullmag::fem
