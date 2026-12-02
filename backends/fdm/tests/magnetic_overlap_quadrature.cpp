#include "../cpu/elastodynamics/elastodynamics_cpu.hpp"
#include "magnetic_overlap_fixture.hpp"
#include "../core/plane_stress_viscosity.hpp"
#include <complex>

int plane_stress_memory_contract() {
    using namespace fullmag::fdm::mel;
    using fullmag::fdm::cpu::CpuElasticMaterial;
    using Z = std::complex<double>;
    const Z dynamic{2.0,1.0};
    const Z schur = dynamic - 1.0/dynamic;
    if (std::abs(schur-Z{1.6,1.2}) > 1e-14) return 101;
    for (double scale : {1e-14, 1.0, 1e11}) {
        CpuElasticMaterial m{};
        for (int i=0; i<6; ++i) {
            m.c_voigt[i][i] = 2*scale;
            m.eta_voigt[i][i] = scale;
            m.bond_m_sigma[i][i] = 1.;
        }
        m.c_voigt[0][2] = m.c_voigt[2][0] = scale;
        for (int i=0; i<3; ++i) m.ps2d_c_oo_inv[i][i] = 0.5/scale;
        if (!plane_stress_traction_error(m,false,false)) return 102;
        for (int i=0; i<6; ++i) for (int j=0; j<6; ++j) m.eta_voigt[i][j] = m.c_voigt[i][j]*1e-14;
        if (plane_stress_traction_error(m,false,false) || !plane_stress_traction_error(m,false,true)) return 103;
        m.mel_law_kind = kMelCubic; m.b1 = 1.0;
        if (!plane_stress_traction_error(m,true,false)) return 104;
        for (auto &row : m.eta_voigt) for (double &x : row) x = 0.;
        m.eta_voigt[3][3] = 1e-14*scale;
        if (plane_stress_traction_error(m,true,true)) return 105;
        m.b2 = 1.0;
        if (!plane_stress_traction_error(m,true,false)) return 106;
    }
    return 0;
}

int main() {
    const int overlap = magnetic_overlap_contract<fullmag::fdm::cpu::CpuElasticMaterial>();
    return overlap ? overlap : plane_stress_memory_contract();
}
