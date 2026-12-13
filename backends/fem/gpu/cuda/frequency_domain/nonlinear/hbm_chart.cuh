#pragma once

#include "gpu/cuda/frequency_domain/nonlinear/workspace.cuh"

#include <math_constants.h>

#include <cmath>
#include <cstddef>
#include <limits>

namespace fullmag::fem::nonlinear::gpu::hbm {

constexpr unsigned threads = 256;

inline unsigned blocks(std::size_t count) {
    const auto n = count / threads + (count % threads != 0);
    if (!n || n > std::numeric_limits<int>::max()) {
        throw std::invalid_argument("HBM batch exceeds the CUDA grid range");
    }
    return static_cast<unsigned>(n);
}

__device__ inline std::size_t index() {
    return static_cast<std::size_t>(blockIdx.x) * blockDim.x + threadIdx.x;
}

template <bool Maximum = false>
__device__ double reduce(double x) {
    __shared__ double scratch[threads];
    const unsigned i = threadIdx.x;
    scratch[i] = isfinite(x) ? x : CUDART_INF;
    __syncthreads();
    for (unsigned stride = threads / 2; stride; stride /= 2) {
        if (i < stride) {
            scratch[i] = Maximum ? fmax(scratch[i], scratch[i + stride])
                                 : scratch[i] + scratch[i + stride];
        }
        __syncthreads();
    }
    const double result = scratch[0];
    __syncthreads();
    return result;
}

struct Vec {
    double x, y, z;
};

__device__ inline Vec read(const double *v) { return {v[0], v[1], v[2]}; }
__device__ inline void write(double *out, Vec v) {
    out[0] = v.x;
    out[1] = v.y;
    out[2] = v.z;
}
__device__ inline Vec operator+(Vec u, Vec v) { return {u.x+v.x, u.y+v.y, u.z+v.z}; }
__device__ inline Vec operator-(Vec u, Vec v) { return {u.x-v.x, u.y-v.y, u.z-v.z}; }
__device__ inline Vec operator*(double s, Vec v) { return {s*v.x, s*v.y, s*v.z}; }
__device__ inline double dot(Vec u, Vec v) { return u.x*v.x + u.y*v.y + u.z*v.z; }
__device__ inline Vec cross(Vec u, Vec v) {
    return {u.y*v.z-u.z*v.y, u.z*v.x-u.x*v.z, u.x*v.y-u.y*v.x};
}
__device__ inline double length(Vec a) { return norm3d(a.x, a.y, a.z); }

__device__ inline double pointwise_defect(double defect, double rate, double rms, double floor) {
    if (!isfinite(defect) || !isfinite(rate) || !isfinite(rms) || !isfinite(floor)) return CUDART_INF;
    if (defect <= floor) return 0.0;
    const double scale = fmax(rate, rms);
    return scale > 0.0 ? defect / scale : CUDART_INF;
}

__device__ inline Vec abs_vec(Vec v) { return {fabs(v.x), fabs(v.y), fabs(v.z)}; }

struct Frame {
    Vec m0, e[2];
    double weight;
};

struct Sample {
    double q[2], rate[2];
    Vec j[2];
    double s;

    __device__ Vec velocity() const { return rate[0] * j[0] + rate[1] * j[1]; }

    // Exact second derivative dJ_i/dq_k of the Lambert map.
    __device__ Vec curvature(const Frame &f, int i, int k) const {
        const Vec a = q[0] * f.e[0] + q[1] * f.e[1];
        const double inv = 0.25 / s;
        const Vec derivative = inv * f.e[k] + (inv * inv * q[k] / s) * a;
        const Vec value = (-q[k] * inv) * f.e[i] - q[i] * derivative;
        return i == k ? value - (f.m0 + inv * a) : value;
    }
};

struct Shape {
    int spins, modes;
    __host__ __device__ int width() const { return 2 * spins; }
    __host__ __device__ int coefficients() const { return width() * modes; }

    // The Fourier representation of d/dtheta is skew-symmetric.
    __device__ double derivative(const double *x, int i) const {
        const int mode = i / width();
        if (!mode) return 0.0;
        return (mode & 1) ? ((mode + 1) / 2) * x[i + width()]
                          : -(mode / 2) * x[i - width()];
    }
    __device__ double weight(const Frame *frame, int i) const {
        return i < coefficients() ? frame[(i % width()) / 2].weight : 1.0;
    }
};

struct Grid {
    Shape shape;
    std::size_t phases;
    const double2 *basis; // [phase][mode] -> (value, derivative)
    const Frame *frame;
    Sample *samples;
    double *m;
    double *field;

    __host__ __device__ std::size_t nodes() const { return phases * shape.spins; }
};

// Multiples of pi avoid a change of frequency convention at weak fields.
static __global__ void make_basis(double2 *basis, std::size_t phases, int modes,
                                  double offset, unsigned long long *counter) {
    mark_kernel(counter);
    const auto i = index();
    if (i >= phases * modes) return;
    const int mode = i % modes;
    if (!mode) {
        basis[i] = make_double2(1.0, 0.0);
        return;
    }
    const double h = (mode + 1) / 2;
    double s, c;
    sincospi(2.0 * h * (static_cast<double>(i / modes) + offset) /
             static_cast<double>(phases), &s, &c);
    constexpr double root2 = 1.4142135623730950488;
    basis[i] = (mode & 1) ? make_double2(root2 * c, -h * root2 * s)
                          : make_double2(root2 * s, h * root2 * c);
}

static __global__ void inverse_seed(Grid g, unsigned long long *counter) {
    mark_kernel(counter);
    const auto i = index();
    if (i >= g.nodes()) return;
    const auto &f = g.frame[i % g.shape.spins];
    const Vec m = read(g.m + 3*i);
    const double z = dot(m, f.m0) / length(m);
    const double a = dot(m, f.e[0]), b = dot(m, f.e[1]);
    // Stay accurate close to the antipode after input validation.
    const double factor = z < 0.0 ? sqrt(2.0 * (1.0 - z)) / hypot(a,b)
                                  : sqrt(2.0 / (1.0 + z)) / length(m);
    g.samples[i].q[0] = factor * a;
    g.samples[i].q[1] = factor * b;
}

static __global__ void project_seed(Grid g, double *out, unsigned long long *counter) {
    mark_kernel(counter);
    const int i = static_cast<int>(index());
    if (i >= g.shape.coefficients()) return;
    const int mode = i / g.shape.width(), spin = (i / 2) % g.shape.spins;
    double value = 0.0;
    for (std::size_t p = 0; p < g.phases; ++p) {
        value += g.basis[p*g.shape.modes + mode].x * g.samples[p*g.shape.spins + spin].q[i & 1];
    }
    out[i] = value / g.phases;
}

static __global__ void synthesize(Grid g, const double *x, int *invalid,
                                   unsigned long long *counter) {
    mark_kernel(counter);
    const auto i = index();
    if (i >= g.nodes()) return;
    const int spin = i % g.shape.spins;
    const auto *basis = g.basis + (i / g.shape.spins) * g.shape.modes;
    const Frame &f = g.frame[spin];
    Sample sample{};
    for (int mode = 0; mode < g.shape.modes; ++mode) {
        const auto *pair = x + mode*g.shape.width() + 2*spin;
        for (int c = 0; c < 2; ++c) {
            sample.q[c] += basis[mode].x * pair[c];
            sample.rate[c] += basis[mode].y * pair[c];
        }
    }
    const double r2 = sample.q[0]*sample.q[0] + sample.q[1]*sample.q[1];
    if (!(r2 < 4.0 * (1.0 - 1.e-12))) {
        atomicExch(invalid, 1);
        return;
    }
    sample.s = sqrt(1.0 - 0.25*r2);
    const Vec transverse = sample.q[0] * f.e[0] + sample.q[1] * f.e[1];
    write(g.m + 3*i, sample.s * transverse + (1.0 - 0.5*r2) * f.m0);
    const Vec normal = f.m0 + (0.25 / sample.s) * transverse;
    for (int c = 0; c < 2; ++c) {
        sample.j[c] = sample.s * f.e[c] - sample.q[c] * normal;
    }
    g.samples[i] = sample;
}

// The field derivative is phase-local. Only two tangent RHS per node are
// needed across the whole temporal band, independently of the number of modes.
static __global__ void tangent_directions(Grid g, double *dm, unsigned long long *counter) {
    mark_kernel(counter);
    const auto i = index();
    if (i >= g.nodes() * g.shape.width()) return;
    const int spin = i % g.shape.spins;
    const int direction = (i / g.shape.spins) % g.shape.width();
    const auto phase = i / (static_cast<std::size_t>(g.shape.spins) * g.shape.width());
    const Vec v = spin == direction / 2
        ? g.samples[phase * g.shape.spins + spin].j[direction & 1] : Vec{};
    write(dm + 3*i, v);
}

} // namespace fullmag::fem::nonlinear::gpu::hbm
