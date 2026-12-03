#pragma once

namespace fullmag::fdm {

#ifdef __CUDACC__
#define FULLMAG_VISCOUS_INLINE __host__ __device__ inline
#else
#define FULLMAG_VISCOUS_INLINE inline
#endif

// The diagonal shear rate lives on edges. Mix it with the cell part of the production operator.
template <class Material>
FULLMAG_VISCOUS_INLINE double snapshot_viscous_stress(const Material &mat, bool plane_stress,
    int i, double theta, const double *rate, const double edge_shear[3]) {
    if (!rate || !mat.has_kv) return 0.0;
    if (plane_stress) {
        const int row = i == 5 ? 2 : i;
        if (i != 0 && i != 1 && i != 5) return 0.0;
        double s = i == 5 ? edge_shear[2] : 0.0;
        for (int j = 0; j < 3; ++j) {
            if (i == 5 && j == 2) continue;
            const double w = row == 2 || j == 2 ? theta : 1.0;
            s += w * mat.ps2d_eta_in_eff[row][j] * rate[j == 2 ? 5 : j];
        }
        return s;
    }
    double s = i >= 3 ? edge_shear[i-3] : 0.0;
    for (int j = 0; j < 6; ++j) {
        if (i < 3 && j < 3) s += mat.eta_voigt[i][j] * rate[j];
        else if (i != j) s += theta * mat.delta_eta_anis[i][j] * rate[j];
    }
    return s;
}

#undef FULLMAG_VISCOUS_INLINE
} // namespace fullmag::fdm
