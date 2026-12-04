#pragma once

#include "magnetic_overlap.hpp"
#include <algorithm>
#include <array>
#include <cmath>
#include <limits>
#include <map>
#include <tuple>
#include <string>
#include <vector>

namespace fullmag::fdm::mel {

// A static Schur recovery is exact in time only when all discarded viscous
// tractions vanish. Use the same material-scale test for CPU HPC and CUDA setup.
template<class Material>
const char *plane_stress_traction_error(const Material &m, bool mobile_spin, bool laser) {
    constexpr int a[3] = {0, 1, 5};
    constexpr int b[3] = {2, 3, 4};
    double cscale = 0.0, etascale = 0.0;
    for (int i=0; i<6; ++i) for (int j=0; j<6; ++j) {
        cscale = std::max(cscale, std::abs(m.c_voigt[i][j]));
        etascale = std::max(etascale, std::abs(m.eta_voigt[i][j]));
    }
    if (etascale == 0.0) return nullptr;
    if (!(cscale > 0.0)) return "singular out-of-plane stiffness";
    constexpr double tolerance = 128.0 * std::numeric_limits<double>::epsilon();
    for (int i=0; i<3; ++i) for (int j=0; j<3; ++j) {
        const double identity = i == j ? 1.0 : 0.0;
        double product = 0.0, bound = identity;
        for (int k=0; k<3; ++k) {
            const double term = m.c_voigt[b[i]][b[k]] * m.ps2d_c_oo_inv[k][j];
            product += term;
            bound += std::abs(term);
        }
        if (!(std::abs(product - identity) <= tolerance * bound)) return "singular out-of-plane stiffness";
    }

    using V = std::array<double,3>;
    const auto compatible = [&](const V &rhs, const V &target) {
        V x{};
        for (int i=0; i<3; ++i) for (int j=0; j<3; ++j)
            x[i] += (m.ps2d_c_oo_inv[i][j] * cscale) * rhs[j];
        for (int i=0; i<3; ++i) {
            double residual = -target[i];
            double bound = std::abs(target[i]);
            for (int j=0; j<3; ++j) {
                const double term = (m.eta_voigt[b[i]][b[j]] / etascale) * x[j];
                residual += term;
                bound += std::abs(term);
            }
            if (!(std::abs(residual) <= tolerance * bound)) return false;
        }
        return true;
    };
    for (int col : a) {
        V rhs{}, target{};
        for (int j=0; j<3; ++j) {
            rhs[j] = m.c_voigt[b[j]][col] / cscale;
            target[j] = m.eta_voigt[b[j]][col] / etascale;
        }
        if (!compatible(rhs,target)) return "in-plane strain rate creates out-of-plane viscous traction";
    }
    if (laser && !compatible({1.,0.,0.},{})) return "time-dependent laser eigenstress requires out-of-plane relaxation";
    if (!mobile_spin || m.mel_law_kind == kMelNone) return nullptr;

    // Independent variations of the symmetric unit-spin dyad, expressed as
    // crystal-frame stresses; rotate each direction to the laboratory film.
    const bool hex = m.mel_law_kind == kMelHexagonal;
    const bool iso = m.mel_law_kind == kMelIsotropic;
    const double n = iso ? m.iso_b_pa : m.b1, t = hex ? m.b2 : 0.;
    const double z = hex ? m.b3 : n;
    const double sh = hex ? m.b4 : (iso ? n : m.b2);
    const double xy = hex ? n : sh;
    const double directions[5][6] = {{n-t,-t,-z,0.,0.,0.},{-t,n-t,-z,0.,0.,0.},
                                     {0.,0.,0.,sh,0.,0.},{0.,0.,0.,0.,sh,0.},{0.,0.,0.,0.,0.,xy}};
    for (const auto &stress : directions) {
        V pb{};
        for (int i=0; i<3; ++i) {
            double bound = 0.0;
            for (int j=0; j<6; ++j) {
                const double term = m.bond_m_sigma[b[i]][j] * stress[j];
                pb[i] += term;
                bound += std::abs(term);
            }
            if (std::abs(pb[i]) <= tolerance * bound) pb[i] = 0.0;
        }
        if (!compatible(pb,{})) return "time-dependent magnetostrictive eigenstress requires out-of-plane relaxation";
    }
    return nullptr;
}

template<class Material, class Drive, class Meta>
bool validate_plane_stress_viscosity(const std::vector<Material> &materials, const std::vector<uint16_t> &mask,
    const fullmag_fdm_elastodynamics_magnetic_ext_v2 *q, const uint8_t *magnetic_flags,
    const Drive *cell_drives, uint32_t drive_count, const Meta *meta, uint32_t meta_count, std::string &error) {
    std::vector<bool> used(materials.size()), mobile(materials.size()), laser(materials.size());
    for (size_t c=0; c<mask.size(); ++c) {
        const auto id = mask[c];
        if (!id || id >= materials.size()) continue;
        used[id] = true;
        if (!materials[id].is_magnetic || (q && magnetic_flags &&
              (magnetic_flags[id-1] & FULLMAG_FDM_MAGNETIC_MATERIAL_STATIONARY))) continue;
        if (q) {
            for (uint32_t k=q->cell_offsets[c]; k<q->cell_offsets[c+1]; ++k)
                if (q->samples[k].ms>0.0) mobile[id] = true;
        } else if (materials[id].ms>0.) mobile[id] = true;
    }
    // Two signed pulses can have exactly opposite stress in a cell. Group
    // their amplitudes by waveform before classifying the transverse load.
    std::map<std::tuple<uint32_t,double,double,double>,double> pulse_amplitudes;
    for (uint32_t k=0; cell_drives && k<drive_count; ++k) {
        const auto &d=cell_drives[k];
        if (d.cell_idx>=mask.size() || mask[d.cell_idx]>=materials.size() || d.peak_iso_stress_pa==0.) continue;
        if (!meta || d.drive_idx>=meta_count) { error="invalid membrane drive metadata"; return false; }
        const auto &m=meta[d.drive_idx];
        if (m.kind==1u) {
            if (meta_count==1u) laser[mask[d.cell_idx]]=true;
            else pulse_amplitudes[{d.cell_idx,m.t0_s,std::max(m.tau_rise_s,1e-30),std::max(m.tau_cool_s,1e-30)}] += d.peak_iso_stress_pa;
        } else if ((m.kind==0u && (m.frequency_hz!=0. || m.env_kind!=0u)) || (m.kind==2u && m.frequency_hz!=0.)) {
            laser[mask[d.cell_idx]]=true;
        }
    }
    for (const auto &pulse : pulse_amplitudes) {
        if (pulse.second!=0.) laser[mask[std::get<0>(pulse.first)]]=true;
    }
    for (size_t id=1; id<materials.size(); ++id) if (used[id]) {
        if (const char *why=plane_stress_traction_error(materials[id], mobile[id], laser[id])) {
            error="fdm_plane_stress_viscous_memory_required: material "+std::to_string(id)+": "+why+
                  ". Resolve the film thickness in 3D to evolve its transverse strain.";
            return false;
        }
    }
    return true;
}

} // namespace fullmag::fdm::mel
