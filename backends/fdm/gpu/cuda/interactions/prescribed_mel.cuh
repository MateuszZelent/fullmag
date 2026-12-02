#pragma once
#include "context.hpp"

namespace fullmag::fdm {

__device__ inline const double *prescribed_mel_form(DevicePrescribedMagneticEnergy field, uint64_t i) {
    return field.coefficients + (field.count == 1 ? 0 : 7*i);
}

template <class Scalar>
__device__ inline double prescribed_mel_density(
    DevicePrescribedMagneticEnergy field, uint64_t i, Scalar x, Scalar y, Scalar z)
{
    const double *a = prescribed_mel_form(field,i);
    return a[6] + a[0]*x*x + a[1]*y*y + a[2]*z*z + a[3]*y*z + a[4]*x*z + a[5]*x*y;
}

template <class Scalar>
__device__ inline void add_prescribed_mel_field(DevicePrescribedMagneticEnergy field, uint64_t i,
    Scalar x, Scalar y, Scalar z, double ms, Scalar &hx, Scalar &hy, Scalar &hz)
{
    if (ms <= 0.0) return;
    const double *a = prescribed_mel_form(field,i);
    const double scale = -1.0 / (1.2566370614359173e-6 * ms);
    hx += static_cast<Scalar>(scale*(2*a[0]*x + a[5]*y + a[4]*z));
    hy += static_cast<Scalar>(scale*(2*a[1]*y + a[5]*x + a[3]*z));
    hz += static_cast<Scalar>(scale*(2*a[2]*z + a[4]*x + a[3]*y));
}

} // namespace fullmag::fdm
