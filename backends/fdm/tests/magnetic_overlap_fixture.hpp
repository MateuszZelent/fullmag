#pragma once

#include "../core/magnetic_overlap.hpp"

#ifdef __CUDACC__
#define FULLMAG_TEST_MEL_HD __host__ __device__
#else
#define FULLMAG_TEST_MEL_HD
#endif

template <class Material>
FULLMAG_TEST_MEL_HD int magnetic_overlap_contract() {
    using namespace fullmag::fdm::mel;
    Material mat{};
    mat.is_magnetic = true;
    mat.include_rotation = true;
    mat.mel_law_kind = kMelCubic;
    mat.b1 = 6.0;
    mat.b2 = 4.0;
    for (int j = 0; j < 3; ++j) mat.crystal_rot[j][j] = 1.0;
    for (int j = 0; j < 6; ++j) mat.bond_m_sigma[j][j] = 1.0;
    const uint32_t offsets[] = {0, 2, 2};
    fullmag_fdm_magnetic_sample_v1 samples[2]{};
    for (auto &sample : samples) {
        sample.cell_weight = 0.25;
        sample.ms = 2.0;
        sample.u_axis[1] = 1.0;
    }
    samples[1].ms = 4.0;
    samples[1].ku1 = 2.0;
    const MagneticQuadrature quadrature{offsets, samples};
    const double s = 0.70710678118654752440;
    double spins[] = {s,s,0,-s,-s,0};
    const double strain[] = {0.01,0,0,0,0,0.02};
    double omega[] = {0,0,0.05};
    double field[6]{};
    auto evaluate = [&](unsigned cell, double *h) {
        return evaluate_magnetic_cell(mat, quadrature, cell, spins, strain, omega, h);
    };
    auto near = [](double a, double b, double tol) {
        return ((a>b)?a-b:b-a) <= tol * (1.0 + ((b>0)?b:-b));
    };
    double density[2]{};
    const auto value = evaluate_magnetic_cell(mat, quadrature, 0, spins, strain, omega, field, density);
    // The local values remain distinct although these two objects contribute zero net cell energy.
    if (!near(density[0],0.05,1e-14) || !near(density[1],-0.05,1e-14)) return 8;
    const auto empty = evaluate(1,nullptr);
    // sigma_xx = f B1 (1/2 - 1/3), sigma_xy = f B2/2.
    if (!near(value.stress[0],0.5,1e-14) || !near(value.stress[5],1.0,1e-14) ||
        !near(empty.energy,0,0) || !near(empty.stress[0],0,0)) return 1;
    // For the rotated y axis at this angle, the quadratic term vanishes.
    if (!near(value.energy,0.025 - 0.25 * 2.0 * 0.05,1e-14)) return 2;
    const double step = 1e-6;
    for (int j = 0; j < 3; ++j) {
        const double old = omega[j];
        omega[j] = old + step;
        const double ep = evaluate(0,nullptr).energy;
        omega[j] = old - step;
        const double em = evaluate(0,nullptr).energy;
        omega[j] = old;
        if (!near((ep-em)/(2*step),2*value.rotation_stress[j],5e-10)) return 4;
    }
    for (int k = 0; k < 6; ++k) {
        double old = spins[k];
        spins[k] = old + step;
        double ep = evaluate(0,nullptr).energy;
        spins[k] = old - step;
        double em = evaluate(0,nullptr).energy;
        spins[k] = old;
        double derivative = (ep-em)/(2.0*step);
        double from_field = -vacuum_permeability*samples[k/3].ms*samples[k/3].cell_weight*field[k];
        if (!near(derivative,from_field,5e-10)) {
            return 3;
        }
    }
    return 0;
}

#undef FULLMAG_TEST_MEL_HD
