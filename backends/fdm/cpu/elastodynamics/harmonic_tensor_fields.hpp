#pragma once

#include "elastodynamics_cpu.hpp"

#include <algorithm>
#include <array>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <complex>
#include <vector>

namespace fullmag::fdm::spectral {

struct HarmonicStencilTerm {
    int dof;
    double w;
};
using HarmonicStencil = std::vector<HarmonicStencilTerm>;

struct HarmonicTensorCell {
    std::array<HarmonicStencil, 6> engineering_strain;
    std::array<std::array<size_t, 4>, 3> edge_ids{};
    std::array<std::array<double, 6>, 2> magnetic_stress{};
};

// The optional host postprocessor consumes the SI solution from the selected
// harmonic solver, including the independent boundary ghost unknowns.
inline bool write_harmonic_cell_tensors(
    const cpu::CpuHpcWorkspace &ws,
    const std::vector<HarmonicTensorCell> &cells,
    const std::array<std::vector<HarmonicStencil>, 3> &edge_gamma,
    const std::vector<int> &magnetic_pair,
    const std::vector<std::complex<double>> &x,
    double omega, bool mechanical_damping, double *strain, double *stress)
{
    using C = std::complex<double>;
    auto eval = [&](const HarmonicStencil &terms) {
        C value{};
        for (const auto &t : terms) value += t.w * x[static_cast<size_t>(t.dof)];
        return value;
    };
    auto store = [](double *out, size_t cell, size_t component, C value) {
        out[12 * cell + 2 * component] = value.real();
        out[12 * cell + 2 * component + 1] = value.imag();
        return std::isfinite(value.real()) && std::isfinite(value.imag());
    };
    if (strain) std::fill_n(strain, 12 * cells.size(), 0.0);
    if (stress) std::fill_n(stress, 12 * cells.size(), 0.0);
    std::vector<std::array<C, 3>> cell_shear(stress ? cells.size() : 0);
    for (size_t c = 0; c < cells.size(); ++c) {
        const auto mid = ws.material_id_mask[c];
        if (!mid) continue;
        std::array<C, 6> eps{};
        for (size_t i = 0; i < 6; ++i) {
            eps[i] = eval(cells[c].engineering_strain[i]);
            if (strain && !store(strain, c, i, i < 3 ? eps[i] : 0.5 * eps[i])) return false;
        }
        if (!stress) continue;
        const auto &mat = ws.materials[mid];
        const double theta = ws.theta_cell[c];
        const int q = magnetic_pair[c];
        for (size_t i = 0; i < 6; ++i) {
            C value{};
            for (size_t j = 0; j < 6; ++j) {
                if (i == j && i >= 3) continue; // shear diagonal lives on edges
                const bool normal = i < 3 && j < 3;
                const double stiffness = normal ? mat.c_voigt[i][j] : theta * mat.delta_c_anis[i][j];
                const double viscosity = normal ? mat.eta_voigt[i][j] : theta * mat.delta_eta_anis[i][j];
                value += C(stiffness, mechanical_damping ? omega * viscosity : 0.0) * eps[j];
            }
            if (q >= 0)
                for (int a = 0; a < 2; ++a) value += cells[c].magnetic_stress[a][i] * x[2 * q + a];
            if (i < 3) {
                if (!store(stress, c, i, value)) return false;
            } else {
                cell_shear[c][i - 3] = value;
            }
        }
    }
    if (!stress) return true;
    for (size_t fam = 0; fam < 3; ++fam) {
        std::vector<C> traction(ws.edges[fam].size());
        for (size_t ei = 0; ei < traction.size(); ++ei) {
            const auto &edge = ws.edges[fam][ei];
            if (edge.kind == cpu::kEdgeAir || edge.n_mech == 0) continue;
            C correction{};
            for (uint8_t i = 0; i < edge.n_mech; ++i) {
                const int cell = edge.cells[i];
                if (cell >= 0) correction += cell_shear[static_cast<size_t>(cell)][fam];
            }
            traction[ei] = correction / static_cast<double>(edge.n_mech) +
                C(edge.c_eff, mechanical_damping ? omega * edge.eta_eff : 0.0) * eval(edge_gamma[fam][ei]);
        }
        for (size_t c = 0; c < cells.size(); ++c) {
            if (!ws.material_id_mask[c]) continue;
            C mean{};
            for (const size_t edge : cells[c].edge_ids[fam]) mean += 0.25 * traction[edge];
            if (!store(stress, c, 3 + fam, mean)) return false;
        }
    }
    return true;
}

} // namespace fullmag::fdm::spectral
