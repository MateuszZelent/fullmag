#pragma once

namespace fullmag::fem {

struct CubicCrystalDerivatives {
    double gradient[3]{};
    double hessian[3][3]{};
    double half_third_vv[3]{};
};

// E = K1 sigma + K2 x²y²z² + K3 sigma², sigma = x²y² + y²z² + z²x².
// v is optional; the last result is grad_m(1/2 v^T Hess(E) v) with v held fixed.
#ifdef __CUDACC__
__host__ __device__
#endif
inline CubicCrystalDerivatives cubic_crystal_derivatives(
    const double m[3], double k1, double k2, double k3, const double *v = nullptr) {
    CubicCrystalDerivatives out{};
    const double sq[3]{m[0] * m[0], m[1] * m[1], m[2] * m[2]};
    const double sigma = sq[0] * sq[1] + sq[1] * sq[2] + sq[2] * sq[0];
    const double slope = k1 + 2.0 * k3 * sigma;
    double grad_sigma[3], hess_sigma[3][3];
    for (int i = 0; i < 3; ++i) {
        const int j = (i + 1) % 3, k = (i + 2) % 3;
        grad_sigma[i] = 2.0 * m[i] * (sq[j] + sq[k]);
        hess_sigma[i][i] = 2.0 * (sq[j] + sq[k]);
        hess_sigma[i][j] = hess_sigma[j][i] = 4.0 * m[i] * m[j];
        out.gradient[i] = slope * grad_sigma[i] + 2.0 * k2 * m[i] * sq[j] * sq[k];
    }
    for (int i = 0; i < 3; ++i) {
        for (int j = 0; j < 3; ++j) {
            const double h_pi = i == j ? 2.0 * sq[(i + 1) % 3] * sq[(i + 2) % 3]
                                       : 4.0 * m[i] * m[j] * sq[3 - i - j];
            out.hessian[i][j] = slope * hess_sigma[i][j] + 2.0 * k3 * grad_sigma[i] * grad_sigma[j] + k2 * h_pi;
        }
    }
    if (!v || (v[0] == 0.0 && v[1] == 0.0 && v[2] == 0.0)) return out;

    double grad_v = 0.0, v_hess_v = 0.0, hess_v[3]{};
    for (int i = 0; i < 3; ++i) {
        for (int j = 0; j < 3; ++j) hess_v[i] += hess_sigma[i][j] * v[j];
        grad_v += grad_sigma[i] * v[i];
        v_hess_v += v[i] * hess_v[i];
    }
    for (int i = 0; i < 3; ++i) {
        const int j = (i + 1) % 3, k = (i + 2) % 3;
        const double half_third_sigma = 2.0 * (m[i] * (v[j] * v[j] + v[k] * v[k])
            + 2.0 * v[i] * (v[j] * m[j] + v[k] * m[k]));
        const double half_third_pi = 2.0 * (m[i] * (v[j] * v[j] * sq[k]
            + 4.0 * m[j] * v[j] * m[k] * v[k] + sq[j] * v[k] * v[k])
            + 2.0 * v[i] * (m[j] * v[j] * sq[k] + sq[j] * m[k] * v[k]));
        out.half_third_vv[i] = slope * half_third_sigma + k2 * half_third_pi
            + k3 * (2.0 * grad_v * hess_v[i] + grad_sigma[i] * v_hess_v);
    }
    return out;
}

} // namespace fullmag::fem
