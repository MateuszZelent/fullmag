/*
 * newell_tensor_fp64.cuh - Newell tensor assembly shared by the FP64 and FP32 lanes.
 *
 * Computes the Newell-Williams-Dunlop (1993) demagnetization tensor in double
 * precision and stores the finished coefficients as double or float.
 *
 * Two-pass algorithm:
 *   Pass 1: Evaluate newell_f / newell_g on the extended grid [-1..n+1]
 *   Pass 2: Apply 27-point stencil, place with octant symmetry
 *
 * Reference: Newell, Williams & Dunlop, J. Geophys. Res. 98 (B6), 1993.
 * Implementation follows Boris Computational Spintronics (DemagTFunc).
 */

#pragma once

#include <cuda_runtime.h>
#include <cmath>

namespace fullmag {
namespace fdm {
namespace {

constexpr int NEWELL_BLOCK = 256;
constexpr int ASYMPTOTIC_DISTANCE = 40;
constexpr double kPi = 3.141592653589793238462643383279502884;

// ---------------------------------------------------------------------------
// Device base functions (direct port from Rust newell.rs)
// ---------------------------------------------------------------------------

__device__ double newell_f_d(double x, double y, double z) {
    double x2 = x * x;
    double y2 = y * y;
    double z2 = z * z;
    double r2 = x2 + y2 + z2;

    if (r2 < 1e-300) return 0.0;

    double r = sqrt(r2);
    double result = (2.0 * x2 - y2 - z2) * r / 6.0;

    // Term 2
    double rxz2 = x2 + z2;
    if (rxz2 > 1e-300) {
        double arg = 2.0 * y * (y + r) / rxz2;
        if (arg > -1.0)
            result += y * (z2 - x2) / 4.0 * log1p(arg);
    }

    // Term 3
    double rxy2 = x2 + y2;
    if (rxy2 > 1e-300) {
        double arg = 2.0 * z * (z + r) / rxy2;
        if (arg > -1.0)
            result += z * (y2 - x2) / 4.0 * log1p(arg);
    }

    // Term 4
    if (fabs(x) > 1e-300)
        result -= x * y * z * atan(y * z / (x * r));

    return result;
}

__device__ double newell_g_d(double x, double y, double z) {
    double x2 = x * x;
    double y2 = y * y;
    double z2 = z * z;
    double r2 = x2 + y2 + z2;

    if (r2 < 1e-300) return 0.0;

    double r = sqrt(r2);
    double result = -x * y * r / 3.0;

    // Term 2
    double rxy2 = x2 + y2;
    if (rxy2 > 1e-300) {
        double arg = 2.0 * z * (z + r) / rxy2;
        if (arg > -1.0)
            result += x * y * z * log1p(arg) / 2.0;
    }

    // Term 3
    double ryz2 = y2 + z2;
    if (ryz2 > 1e-300) {
        double arg = 2.0 * x * (x + r) / ryz2;
        if (arg > -1.0)
            result += y * (3.0 * z2 - y2) * log1p(arg) / 12.0;
    }

    // Term 4
    double rxz2 = x2 + z2;
    if (rxz2 > 1e-300) {
        double arg = 2.0 * y * (y + r) / rxz2;
        if (arg > -1.0)
            result += x * (3.0 * z2 - x2) * log1p(arg) / 12.0;
    }

    // Term 5
    if (fabs(z) > 1e-300)
        result -= z2 * z / 6.0 * atan(x * y / (z * r));

    // Term 6
    if (fabs(y) > 1e-300)
        result -= y2 * z / 2.0 * atan(x * z / (y * r));

    // Term 7
    if (fabs(x) > 1e-300)
        result -= x2 * z / 2.0 * atan(y * z / (x * r));

    return result;
}

// ---------------------------------------------------------------------------
// Pass 1: Evaluate f/g values on extended grid
//
// fsx × fsy × fsz grid with 6 interleaved values per point:
//   [f(x,y,z), f(y,x,z), f(z,y,x), g(x,y,z), g(x,z,y), g(y,z,x)]
// ---------------------------------------------------------------------------
__global__ void newell_fill_fg_kernel(
    double * __restrict__ fg,
    int fsx, int fsy, int fsz,
    double dx, double dy, double dz)
{
    int idx = blockIdx.x * blockDim.x + threadIdx.x;
    int total = fsx * fsy * fsz;
    if (idx >= total) return;

    int k = idx / (fsy * fsx);
    int rem = idx - k * fsy * fsx;
    int j = rem / fsx;
    int i = rem - j * fsx;

    double x = (double)(i - 1) * dx;
    double y = (double)(j - 1) * dy;
    double z = (double)(k - 1) * dz;

    int base = idx * 6;
    fg[base + 0] = newell_f_d(x, y, z);
    fg[base + 1] = newell_f_d(y, x, z);
    fg[base + 2] = newell_f_d(z, y, x);
    fg[base + 3] = newell_g_d(x, y, z);
    fg[base + 4] = newell_g_d(x, z, y);
    fg[base + 5] = newell_g_d(y, z, x);
}

// ---------------------------------------------------------------------------
// Kahan-Neumaier compensated summation (device)
// ---------------------------------------------------------------------------
__device__ double kahan_sum_27(const double terms[27]) {
    double sum = 0.0;
    double comp = 0.0;
    for (int t = 0; t < 27; ++t) {
        double v = terms[t];
        double s = sum + v;
        if (fabs(sum) >= fabs(v))
            comp += (sum - s) + v;
        else
            comp += (v - s) + sum;
        sum = s;
    }
    return sum + comp;
}

// ---------------------------------------------------------------------------
// Asymptotic approximations
// ---------------------------------------------------------------------------
__device__ double asymptotic_nxx_d(double x, double y, double z, double vol) {
    double r2 = x*x + y*y + z*z;
    double r = sqrt(r2);
    double r3 = r2 * r;
    return (1.0/r3 - 3.0*x*x/(r3*r2)) / (4.0*kPi) * vol;
}

__device__ double asymptotic_nxy_d(double x, double y, double z, double vol) {
    double r2 = x*x + y*y + z*z;
    double r = sqrt(r2);
    double r5 = r2*r2*r;
    return -3.0*x*y / (4.0*kPi*r5) * vol;
}

// A thin axis can extend beyond the f/g table while still in the near field.
// Keep this path out of the cached stencil and permute the basis, not the steps.
__device__ __noinline__ double newell_direct_component(
    int component, int i, int j, int k, double dx, double dy, double dz)
{
    double terms[27];
    for (int t = 0; t < 27; ++t) {
        const int a = t % 3 - 1, b = t / 3 % 3 - 1, c = t / 9 - 1;
        const double x = (i + a) * dx, y = (j + b) * dy, z = (k + c) * dz;
        const int weight = (a ? -1 : 2) * (b ? -1 : 2) * (c ? -1 : 2);
        double value;
        switch (component) {
            case 0: value = newell_f_d(x, y, z); break;
            case 1: value = newell_f_d(y, x, z); break;
            case 2: value = newell_f_d(z, y, x); break;
            case 3: value = newell_g_d(x, y, z); break;
            case 4: value = newell_g_d(x, z, y); break;
            default: value = newell_g_d(y, z, x); break;
        }
        terms[t] = weight * value;
    }
    return kahan_sum_27(terms) / (4.0 * kPi * dx * dy * dz);
}

// ---------------------------------------------------------------------------
// Pass 2: Apply stencil + octant placement
//
// Each thread handles one (i,j,k) from the first octant: 0<=i<nx, 0<=j<ny, 0<=k<nz.
// KernelReal is the storage type of the finished coefficients. The stencil itself
// must stay double: f and g grow like r^3 while the result falls like h^6/r^3, so
// float cancellation leaves an absolute error of order eps*(r/h)^3/(4*pi) in N.
// ---------------------------------------------------------------------------
template <typename KernelReal>
__global__ void newell_stencil_and_place_kernel(
    const double * __restrict__ fg,  // interleaved f/g values
    KernelReal * __restrict__ n_xx,
    KernelReal * __restrict__ n_yy,
    KernelReal * __restrict__ n_zz,
    KernelReal * __restrict__ n_xy,
    KernelReal * __restrict__ n_xz,
    KernelReal * __restrict__ n_yz,
    int nx, int ny, int nz,
    int px, int py, int pz,
    int fsx, int fsy,
    double dx, double dy, double dz)
{
    int idx = blockIdx.x * blockDim.x + threadIdx.x;
    int total = nx * ny * nz;
    if (idx >= total) return;

    int k = idx / (ny * nx);
    int rem = idx - k * ny * nx;
    int j = rem / nx;
    int i = rem - j * nx;

    double nxx, nyy, nzz, nxy, nxz, nyz;

    const double x = i * dx, y = j * dy, z = k * dz;
    const double radius = ASYMPTOTIC_DISTANCE * fmax(dx, fmax(dy, dz));
    // Preserve the single-plane CUDA convention. For open 3D cells use
    // the same physical distance as the Rust self and shifted kernels.
    const bool use_asymptotic = nz == 1
        ? double(i) * i + double(j) * j >= ASYMPTOTIC_DISTANCE * ASYMPTOTIC_DISTANCE
        : x * x + y * y + z * z >= radius * radius;

    if (use_asymptotic) {
        double vol = dx * dy * dz;
        nxx = asymptotic_nxx_d(x, y, z, vol);
        nyy = asymptotic_nxx_d(y, x, z, vol);
        nzz = asymptotic_nxx_d(z, y, x, vol);
        nxy = asymptotic_nxy_d(x, y, z, vol);
        nxz = asymptotic_nxy_d(x, z, y, vol);
        nyz = asymptotic_nxy_d(y, z, x, vol);
    } else if (i >= ASYMPTOTIC_DISTANCE || j >= ASYMPTOTIC_DISTANCE ||
               k >= ASYMPTOTIC_DISTANCE) {
        nxx = newell_direct_component(0, i, j, k, dx, dy, dz);
        nyy = newell_direct_component(1, i, j, k, dx, dy, dz);
        nzz = newell_direct_component(2, i, j, k, dx, dy, dz);
        nxy = newell_direct_component(3, i, j, k, dx, dy, dz);
        nxz = newell_direct_component(4, i, j, k, dx, dy, dz);
        nyz = newell_direct_component(5, i, j, k, dx, dy, dz);
    } else {
        // Apply the 27-point stencil to each interleaved f/g component.
        auto fg_val = [fg](int comp, int a, int b, int c, int fsx, int fsy) -> double {
            int flat = c * fsy * fsx + b * fsx + a;
            return fg[flat * 6 + comp];
        };

        auto stencil = [&fg_val, fsx, fsy](int comp, int ci, int cj, int ck,
                                            double hx, double hy, double hz) -> double {
            ci += 1; cj += 1; ck += 1;  // offset
            double terms[27] = {
                8.0  * fg_val(comp, ci, cj, ck, fsx, fsy),
                -4.0 * fg_val(comp, ci+1, cj, ck, fsx, fsy),
                -4.0 * fg_val(comp, ci-1, cj, ck, fsx, fsy),
                -4.0 * fg_val(comp, ci, cj+1, ck, fsx, fsy),
                -4.0 * fg_val(comp, ci, cj-1, ck, fsx, fsy),
                -4.0 * fg_val(comp, ci, cj, ck+1, fsx, fsy),
                -4.0 * fg_val(comp, ci, cj, ck-1, fsx, fsy),
                2.0  * fg_val(comp, ci-1, cj-1, ck, fsx, fsy),
                2.0  * fg_val(comp, ci-1, cj+1, ck, fsx, fsy),
                2.0  * fg_val(comp, ci+1, cj-1, ck, fsx, fsy),
                2.0  * fg_val(comp, ci+1, cj+1, ck, fsx, fsy),
                2.0  * fg_val(comp, ci-1, cj, ck-1, fsx, fsy),
                2.0  * fg_val(comp, ci-1, cj, ck+1, fsx, fsy),
                2.0  * fg_val(comp, ci+1, cj, ck-1, fsx, fsy),
                2.0  * fg_val(comp, ci+1, cj, ck+1, fsx, fsy),
                2.0  * fg_val(comp, ci, cj-1, ck-1, fsx, fsy),
                2.0  * fg_val(comp, ci, cj-1, ck+1, fsx, fsy),
                2.0  * fg_val(comp, ci, cj+1, ck-1, fsx, fsy),
                2.0  * fg_val(comp, ci, cj+1, ck+1, fsx, fsy),
                -fg_val(comp, ci-1, cj-1, ck-1, fsx, fsy),
                -fg_val(comp, ci-1, cj-1, ck+1, fsx, fsy),
                -fg_val(comp, ci-1, cj+1, ck-1, fsx, fsy),
                -fg_val(comp, ci+1, cj-1, ck-1, fsx, fsy),
                -fg_val(comp, ci-1, cj+1, ck+1, fsx, fsy),
                -fg_val(comp, ci+1, cj-1, ck+1, fsx, fsy),
                -fg_val(comp, ci+1, cj+1, ck-1, fsx, fsy),
                -fg_val(comp, ci+1, cj+1, ck+1, fsx, fsy),
            };
            return kahan_sum_27(terms) / (4.0 * kPi * hx * hy * hz);
        };

        // comp 0=f_xx, 1=f_yy, 2=f_zz, 3=g_xy, 4=g_xz, 5=g_yz
        nxx = stencil(0, i, j, k, dx, dy, dz);
        nyy = stencil(1, i, j, k, dy, dx, dz);
        nzz = stencil(2, i, j, k, dz, dy, dx);
        nxy = stencil(3, i, j, k, dx, dy, dz);
        nxz = stencil(4, i, j, k, dx, dz, dy);
        nyz = stencil(5, i, j, k, dy, dz, dx);
    }

    // Octant placement
    auto pidx = [px, py](int a, int b, int c) -> int {
        return c * py * px + b * px + a;
    };

    int xs[2], ys[2], zs[2];
    double sx_arr[2], sy_arr[2], sz_arr[2];
    int n_xs, n_ys, n_zs;

    if (i == 0) { xs[0] = 0; sx_arr[0] = 1.0; n_xs = 1; }
    else { xs[0] = i; sx_arr[0] = 1.0; xs[1] = px - i; sx_arr[1] = -1.0; n_xs = 2; }

    if (j == 0) { ys[0] = 0; sy_arr[0] = 1.0; n_ys = 1; }
    else { ys[0] = j; sy_arr[0] = 1.0; ys[1] = py - j; sy_arr[1] = -1.0; n_ys = 2; }

    if (k == 0) { zs[0] = 0; sz_arr[0] = 1.0; n_zs = 1; }
    else { zs[0] = k; sz_arr[0] = 1.0; zs[1] = pz - k; sz_arr[1] = -1.0; n_zs = 2; }

    for (int xi = 0; xi < n_xs; ++xi) {
        for (int yi = 0; yi < n_ys; ++yi) {
            for (int zi = 0; zi < n_zs; ++zi) {
                if (xs[xi] < 0 || xs[xi] >= px ||
                    ys[yi] < 0 || ys[yi] >= py ||
                    zs[zi] < 0 || zs[zi] >= pz) {
                    continue;
                }
                int p = pidx(xs[xi], ys[yi], zs[zi]);
                double sx = sx_arr[xi], sy = sy_arr[yi], sz = sz_arr[zi];
                n_xx[p] = static_cast<KernelReal>(nxx);
                n_yy[p] = static_cast<KernelReal>(nyy);
                n_zz[p] = static_cast<KernelReal>(nzz);
                n_xy[p] = static_cast<KernelReal>(nxy * sx * sy);
                n_xz[p] = static_cast<KernelReal>(nxz * sx * sz);
                n_yz[p] = static_cast<KernelReal>(nyz * sy * sz);
            }
        }
    }
}

} // namespace
} // namespace fdm
} // namespace fullmag
