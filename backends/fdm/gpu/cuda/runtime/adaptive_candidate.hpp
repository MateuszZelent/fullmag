#pragma once

#include <cmath>

#if defined(__CUDACC__)
#define FULLMAG_FDM_CANDIDATE_HD __host__ __device__ __forceinline__
#else
#define FULLMAG_FDM_CANDIDATE_HD inline
#endif

namespace fullmag::fdm {

// Match the high-order stage arithmetic in the selected storage precision.
// The norm is evaluated in double precision before the unit projection.
template <typename Scalar>
FULLMAG_FDM_CANDIDATE_HD Scalar adaptive_rk23_raw_component(
    Scalar m, Scalar k1, Scalar k2, Scalar k3, Scalar dt)
{
    return m + dt * (Scalar(2.0 / 9.0) * k1 + Scalar(1.0 / 3.0) * k2 +
                     Scalar(4.0 / 9.0) * k3);
}

template <typename Scalar>
FULLMAG_FDM_CANDIDATE_HD Scalar adaptive_dp45_raw_component(
    Scalar m, Scalar k1, Scalar k3, Scalar k4, Scalar k5, Scalar k6, Scalar dt)
{
    return m + dt * (Scalar(35.0 / 384.0) * k1 + Scalar(500.0 / 1113.0) * k3 +
                     Scalar(125.0 / 192.0) * k4 - Scalar(2187.0 / 6784.0) * k5 +
                     Scalar(11.0 / 84.0) * k6);
}

template <typename Scalar>
FULLMAG_FDM_CANDIDATE_HD double adaptive_candidate_norm(Scalar x, Scalar y, Scalar z) {
    const double dx = static_cast<double>(x);
    const double dy = static_cast<double>(y);
    const double dz = static_cast<double>(z);
    return sqrt(dx * dx + dy * dy + dz * dz);
}

} // namespace fullmag::fdm

#undef FULLMAG_FDM_CANDIDATE_HD
