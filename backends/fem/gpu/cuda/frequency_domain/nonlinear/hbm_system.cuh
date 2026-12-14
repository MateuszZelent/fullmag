#pragma once

#include "cpu/frequency_domain/nonlinear/orbit_chart.hpp"
#include "gpu/cuda/frequency_domain/nonlinear/hbm_newton.cuh"
#include "gpu/frequency_domain/nonlinear/orbit_field.hpp"
#include "src/frequency_domain/orbit_phase_grid.hpp"

#include <numeric>
#include <vector>

namespace fullmag::fem::nonlinear::gpu::hbm {

struct Layout {
    Shape shape;
    std::size_t phases, validation, output, seed;

    std::size_t capacity() const { return std::max({phases, validation, output, seed}); }

    static Layout make(std::size_t spins, std::size_t k, std::size_t phases,
                       std::size_t validation, std::size_t output, std::size_t seed,
                       int continuation = 0) {
        constexpr auto max32 = std::numeric_limits<std::uint32_t>::max();
        if (!spins || k > max32 || phases > max32 || validation > max32 ||
            !valid_orbit_phase_grid(k, phases, validation)) {
            throw std::invalid_argument("invalid HBM spin count or phase grid");
        }
        const auto modes = 2*k + 1;
        if (seed < modes || output < modes ||
            spins > (std::numeric_limits<int>::max() - threads - 2) / (2*modes)) {
            throw std::invalid_argument("invalid HBM Fourier rank or sample count");
        }
        if (!phases) phases = std::max<std::size_t>(8*k + 1, 64);
        if (!validation) validation = 2*phases + 1;
        Layout result{{static_cast<int>(spins), static_cast<int>(modes)},
                      phases, validation, output, seed};
        const std::size_t width = result.shape.width(), n = result.shape.coefficients() + 2;
        const auto nodes = checked_product(result.capacity(), spins);
        const auto rows = checked_product(phases, width);
        StorageEstimate storage;
        storage.add<double>(checked_product(n, n));   // bordered Newton matrix
        storage.add<double>(checked_product(5, n));   // state, trial, residual, step, seed
        if (continuation) {
            storage.add<double>(checked_product(3, n));  // accepted endpoints and PALC normal
            storage.add<double>(spins); // Gilbert alpha
        }
        if (continuation == 2) {
            storage.add<double>(checked_product(3, nodes));  // direct current torque
            storage.add<double>(checked_product(checked_product(rows, spins), 3));  // torque JVPs
            storage.add<double2>(k);  // correlations for aligning fixed-current anchors
        }
        storage.add<double>(8 + k);
        storage.add<int>(n + 2);
        storage.add<Frame>(spins);
        for (auto count : {phases, validation, output, seed}) {
            storage.add<double2>(checked_product(count, modes));
        }
        storage.add<Sample>(nodes);
        storage.add<double>(checked_product(nodes, 6)); // m, H
        storage.add<double>(checked_product(checked_product(rows, spins), 6)); // dm, dH
        storage.add<double>(rows);
        storage.add<double2>(checked_product(rows, width + 2));
        storage.require_available("dense GPU HBM buffer set");
        return result;
    }
};

inline bool positive(double x) { return x > 0.0 && std::isfinite(x); }
inline bool tolerance(double x) { return x > 0.0 && x < 1.0; }

inline void validate_vectors(const double *v, std::size_t count) {
    if (!v) throw std::invalid_argument("missing HBM magnetization input");
    for (std::size_t i = 0; i < count; ++i) {
        if (!(std::abs(fd::orbit_chart::norm(v + 3*i) - 1.0) <= 1.e-10)) {
            throw std::invalid_argument("HBM magnetization must contain finite unit vectors");
        }
    }
}

struct Chart {
    std::vector<double> reference, axes;
    std::vector<Frame> frames;
    double total_action = 0.0;

    Chart(const double *m0, const double *weights, std::size_t spins) {
        validate_vectors(m0, spins);
        if (!weights) throw std::invalid_argument("missing HBM spin actions");
        for (std::size_t i = 0; i < spins; ++i) {
            if (!positive(weights[i])) throw std::invalid_argument("invalid HBM spin action");
            total_action += weights[i];
        }
        if (!positive(total_action)) throw std::invalid_argument("invalid HBM total spin action");
        reference.assign(m0, m0 + 3*spins);
        fd::orbit_chart::normalize_reference(reference);
        if (!fd::orbit_chart::make_tangent_frames(reference.data(), spins, axes)) {
            throw std::invalid_argument("invalid HBM tangent frame");
        }
        const auto vector = [](const double *v) -> Vec { return {v[0], v[1], v[2]}; };
        frames.reserve(spins);
        for (std::size_t i = 0; i < spins; ++i) {
            frames.push_back({vector(reference.data()+3*i),
                {vector(axes.data()+6*i), vector(axes.data()+6*i+3)}, weights[i]/total_action});
        }
    }
};

static __global__ void harmonic_power(Shape shape, const Frame *frame, const double *x,
                                      double *power, unsigned long long *counter) {
    mark_kernel(counter);
    const int first = (2 * blockIdx.x + 1) * shape.width();
    double total = 0;
    for (int j = threadIdx.x; j < 2*shape.width(); j += threads) {
        const double a = x[first+j];
        const double weight = frame ? frame[(j % shape.width()) / 2].weight : 1.0;
        total += weight * a * a;
    }
    const double sum = reduce(total);
    if (!threadIdx.x) power[blockIdx.x] = sum;
}

// Reuse Fourier tables, chart, field, tangent batches and LU storage throughout
// a branch. No Fourier coefficient or field is downloaded by a Newton step.
struct Balance : Corrector {
    OrbitField &provider;
    const Layout layout;
    Chart chart;
    Buffer<Frame> frames;
    Buffer<double2> projection_basis, validation_basis, output_basis, seed_basis;
    Buffer<Sample> samples;
    Buffer<double> m, h, dm, dh, local_residual, seed_state, power;
    Buffer<double2> local_jacobian;
    Buffer<int> invalid;

    Balance(OrbitField &field, Layout l, const double *m0, const double *weights)
        : Corrector(field.workspace(), l.shape), provider(field), layout(l),
          chart(m0, weights, shape.spins), frames(ws, shape.spins),
          projection_basis(ws, layout.phases * shape.modes),
          validation_basis(ws, layout.validation * shape.modes),
          output_basis(ws, layout.output * shape.modes), seed_basis(ws, layout.seed * shape.modes),
          samples(ws, layout.capacity() * shape.spins), m(ws, 3*samples.size()), h(ws, m.size()),
          dm(ws, 3*layout.phases*shape.spins*shape.width()), dh(ws, dm.size()),
          local_residual(ws, layout.phases*shape.width()), seed_state(ws, x.size()),
          power(ws, shape.modes/2), local_jacobian(ws, local_residual.size()*(shape.width()+2)),
          invalid(ws, 1) {
        frames.upload(chart.frames.data(), chart.frames.size());
        const auto init = [&](Buffer<double2> &basis, std::size_t phases, double offset) {
            make_basis<<<blocks(basis.size()), threads, 0, ws.stream()>>>(
                basis.data(), phases, shape.modes, offset, ws.counter());
            ws.launched("HBM Fourier basis");
        };
        init(projection_basis, layout.phases, 0.0);
        init(validation_basis, layout.validation, 0.37);
        init(output_basis, layout.output, 0.0);
        init(seed_basis, layout.seed, 0.0);
    }

    Grid grid(const Buffer<double2> &basis) {
        return {shape, basis.size()/shape.modes, basis.data(), frames.data(),
                samples.data(), m.data(), h.data()};
    }

    void initialize(const double *input) {
        auto g = grid(seed_basis);
        validate_vectors(input, g.nodes());
        for (std::size_t i = 0; i < g.nodes(); ++i) {
            const auto spin = i % shape.spins;
            if (fd::orbit_chart::reaches_antipode(input+3*i, chart.reference.data()+3*spin)) {
                throw std::invalid_argument("HBM seed intersects the Lambert antipode");
            }
        }
        m.upload(input, 3*g.nodes());
        inverse_seed<<<blocks(g.nodes()), threads, 0, ws.stream()>>>(g, ws.counter());
        ws.launched("HBM inverse Lambert map");
        x.zero();
        project_seed<<<blocks(shape.coefficients()), threads, 0, ws.stream()>>>(g, x.data(), ws.counter());
        ws.launched("HBM seed Fourier transform");
    }

    void set_scalars(double omega, double auxiliary) {
        const double values[]{omega, auxiliary};
        check_cuda(cudaMemcpyAsync(x.data()+shape.coefficients(), values, sizeof(values),
                                   cudaMemcpyHostToDevice, ws.stream()), "upload HBM coordinates");
        ws.synchronize();
        ws.stats().h2d_bytes += sizeof(values);
    }

    std::array<double, 2> scalars(const Buffer<double> &point) {
        std::array<double, 2> values{};
        check_cuda(cudaMemcpyAsync(values.data(), point.data()+shape.coefficients(), sizeof(values),
                                   cudaMemcpyDeviceToHost, ws.stream()), "read HBM coordinates");
        ws.synchronize();
        ws.stats().d2h_bytes += sizeof(values);
        return values;
    }

    bool reconstruct(Grid g, const Buffer<double> &point) {
        invalid.zero();
        synthesize<<<blocks(g.nodes()), threads, 0, ws.stream()>>>(g, point.data(), invalid.data(), ws.counter());
        ws.launched("HBM sphere synthesis");
        int status = 0;
        invalid.download(&status, 1);
        return status == 0;
    }

    void tangent_batch(Grid g, double *dtau = nullptr, double current = 0.0) {
        tangent_directions<<<blocks(dm.size()/3), threads, 0, ws.stream()>>>(g, dm.data(), ws.counter());
        ws.launched("HBM tangent directions");
        provider.evaluate_jvp_batch(g.m, dm.data(), g.phases, shape.width(), dh.data(), dtau, current);
    }

    void project(Grid g) {
        project_residual<<<blocks(shape.coefficients()), threads, 0, ws.stream()>>>(
            g, local_residual.data(), residual.data(), ws.counter());
        ws.launched("HBM residual projection");
    }

    void assemble_coefficients(Grid g, int n) {
        project_jacobian<<<blocks(static_cast<std::size_t>(n)*shape.coefficients()), threads, 0, ws.stream()>>>(
            g, n, local_jacobian.data(), jacobian.data(), ws.counter());
        ws.launched("HBM Jacobian projection");
    }

    void verify_period(bool weighted = true) {
        harmonic_power<<<static_cast<unsigned>(power.size()), threads, 0, ws.stream()>>>(
            shape, weighted ? frames.data() : nullptr, x.data(), power.data(), ws.counter());
        ws.launched("HBM fundamental period");
        std::vector<double> powers(power.size());
        power.download(powers.data(), powers.size());
        const double max = *std::max_element(powers.begin(), powers.end());
        std::size_t divisor = 0;
        for (std::size_t i = 0; i < powers.size(); ++i) {
            if (powers[i] > 1.e-20 * max) divisor = std::gcd(divisor, i+1);
        }
        if (!positive(max) || divisor != 1) throw Nonconvergence("HBM period is not fundamental");
    }

    template <typename Result>
    void publish_samples(Result &result) {
        const auto output = grid(output_basis);
        if (!reconstruct(output, x)) throw Nonconvergence("output grid reaches the Lambert antipode");
        result.spin_count = shape.spins;
        result.seed_phase_count = layout.seed;
        result.harmonics = shape.modes / 2;
        result.phase_samples = layout.phases;
        result.validation_samples = layout.validation;
        result.reference_m_aos = chart.reference;
        result.tangent_frame_xyz = chart.axes;
        result.q_coefficients_aos.resize(shape.coefficients());
        x.download(result.q_coefficients_aos.data(), result.q_coefficients_aos.size());
        result.sampled_m_aos.resize(3*output.nodes());
        m.download(result.sampled_m_aos.data(), result.sampled_m_aos.size());
    }
};

} // namespace fullmag::fem::nonlinear::gpu::hbm
