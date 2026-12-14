#pragma once

#include "gpu/cuda/frequency_domain/nonlinear/hbm_system.cuh"

namespace fullmag::fem::nonlinear::gpu::hbm {

// 2C measures chart displacements per Fourier mode. Both scalar
// coordinates have unit weight. The RF metric omits this mode factor.
__device__ inline double continuation_weight(Shape shape, const Frame *frames, int n, int i) {
    const double weight = shape.weight(frames, i);
    return n == shape.coefficients()+2 && i < shape.coefficients() ? weight / shape.modes : weight;
}

// x stores unscaled chart coefficients and dimensionless scalar coordinates.
// Preserve the two accepted points across Newton iterations, retries and
// changes of arclength. The parameter follows the oriented secant through a fold.
static __global__ void secant_predictor(Shape shape, const Frame *frames, int n,
                                         const double *previous, const double *current,
                                         double distance, double *normal, double *state,
                                         unsigned long long *counter) {
    mark_kernel(counter);
    double norm2 = 0.0;
    for (int i = threadIdx.x; i < n; i += threads) {
        const double delta = current[i] - previous[i];
        norm2 += continuation_weight(shape, frames, n, i) * delta * delta;
    }
    const double length = sqrt(reduce(norm2));
    const double inverse = length > 0.0 && isfinite(length) ? 1.0 / length : CUDART_NAN;
    for (int i = threadIdx.x; i < n; i += threads) {
        const double velocity = (current[i] - previous[i]) * inverse;
        normal[i] = continuation_weight(shape, frames, n, i) * velocity;
        state[i] = current[i] + distance * velocity;
    }
    if (!threadIdx.x && n == shape.coefficients() + 1) state[n] = 0.0;
}

static __global__ void arclength_plane(int n, const double *normal, const double *current,
                                        double distance, double scale, const double *state,
                                        double *residual,
                                        double *jacobian, int scalar_offset, double2 delta,
                                        unsigned long long *counter) {
    mark_kernel(counter);
    double sum = 0.0;
    for (int i = threadIdx.x; i < n; i += threads) {
        if (jacobian) jacobian[static_cast<std::size_t>(n)*i + n-1] = normal[i] / scale;
        if (residual) {
            const double displacement = i < scalar_offset ? state[i] - current[i]
                : (i == scalar_offset ? delta.x : delta.y);
            sum += normal[i] * displacement;
        }
    }
    if (residual) {
        const double projection = reduce(sum);
        if (!threadIdx.x) residual[n-1] = (projection - distance) / scale;
    }
}

struct Continuation : Balance {
    Buffer<double> previous, current, normal;
    const int dimension;
    double arc_step = 0.0;
    int anchors = 0;

    Continuation(OrbitField &provider, Layout l, const double *m0, const double *weights, int extra)
        : Balance(provider, l, m0, weights), previous(ws, x.size()), current(ws, x.size()),
          normal(ws, x.size()), dimension(shape.coefficients()+extra) {
        if (extra != 1 && extra != 2) throw std::invalid_argument("invalid HBM continuation layout");
    }

    void remember() {
        previous.swap(current);
        current.copy_from(x.data(), x.size());
        anchors = std::min(anchors+1, 2);
    }

    void predict(double distance) {
        if (anchors != 2 || !positive(distance) || distance > 2.0) {
            throw std::invalid_argument("PALC requires two accepted anchors and a positive arc step");
        }
        arc_step = distance;
        secant_predictor<<<1, threads, 0, ws.stream()>>>(
            shape, frames.data(), dimension, previous.data(), current.data(), arc_step,
            normal.data(), x.data(), ws.counter());
        ws.launched("HBM PALC secant predictor");
    }

    double plane_scale() const {
        return dimension == shape.coefficients()+2 ? arc_step : std::min(1.0, arc_step);
    }

    void plane(const Buffer<double> &point, bool derivative) {
        arclength_plane<<<1, threads, 0, ws.stream()>>>(
            dimension, normal.data(), current.data(), arc_step, plane_scale(), point.data(),
            derivative ? nullptr : residual.data(), derivative ? jacobian.data() : nullptr,
            dimension, make_double2(0, 0), ws.counter());
        ws.launched("HBM PALC orthogonality");
    }

    // Test the displacement of the physical values to be published.
    // Tiny steps can otherwise accept a duplicate after rounding to SI.
    double published_plane(double first_delta, double second_delta = 0.0) {
        arclength_plane<<<1, threads, 0, ws.stream()>>>(
            dimension, normal.data(), current.data(), arc_step, plane_scale(), x.data(),
            residual.data(),
            nullptr, shape.coefficients(), make_double2(first_delta, second_delta), ws.counter());
        ws.launched("HBM PALC published displacement");
        double defect = 0.0;
        check_cuda(cudaMemcpyAsync(&defect, residual.data()+dimension-1, sizeof(double),
                                   cudaMemcpyDeviceToHost, ws.stream()), "read HBM PALC defect");
        ws.synchronize();
        ws.stats().d2h_bytes += sizeof(double);
        return std::abs(defect);
    }

    void publish_orbit(std::vector<double> &data) {
        const auto output = grid(output_basis);
        if (!reconstruct(output, x)) throw Nonconvergence("HBM output reaches the Lambert antipode");
        data.resize(3*output.nodes());
        m.download(data.data(), data.size());
    }
};

} // namespace fullmag::fem::nonlinear::gpu::hbm
