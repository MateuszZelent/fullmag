#pragma once

#include <array>
#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <vector>

namespace thermal_statistics {

constexpr size_t cells = 256;
constexpr size_t steps = 256;
constexpr double mean_limit = 0.03;
constexpr double variance_limit = 0.05;
constexpr double correlation_limit = 0.03;

inline void require(bool condition, const char *message) {
    if (!condition) {
        std::fprintf(stderr, "FAIL: %s\n", message);
        std::exit(1);
    }
}

// The bare gamma is gamma_mu0 in m/(A s). Each component has this variance.
inline double expected_sigma(double alpha, double temperature, double gamma,
                             double ms, double volume, double dt) {
    constexpr double kb = 1.380649e-23;
    constexpr double mu0 = 4.0e-7 * 3.14159265358979323846;
    return std::sqrt(2.0 * alpha * kb * temperature / (gamma * mu0 * ms * volume * dt));
}

struct Pair {
    size_t n = 0;
    double x = 0.0, y = 0.0, xx = 0.0, yy = 0.0, xy = 0.0;
    void add(double a, double b) {
        require(std::isfinite(a) && std::isfinite(b), "non-finite thermal sample");
        ++n;
        x += a; y += b; xx += a * a; yy += b * b; xy += a * b;
    }
    double correlation() const {
        const double count = static_cast<double>(n);
        const double vx = xx - x * x / count;
        const double vy = yy - y * y / count;
        require(vx > 0.0 && vy > 0.0, "zero thermal sample variance");
        return (xy - x * y / count) / std::sqrt(vx * vy);
    }
};

struct Statistics {
    double sigma;
    size_t step_count = 0;
    std::array<Pair, 3> components{}, cross{}, lag{};
    std::vector<std::array<double, 3>> previous;

    explicit Statistics(double expected) : sigma(expected) {
        require(std::isfinite(sigma) && sigma > 0.0, "invalid expected FDT sigma");
    }

    void add(const std::vector<std::array<double, 3>> &field) {
        require(field.size() == cells, "unexpected thermal cell count");
        std::vector<std::array<double, 3>> normalized(cells);
        for (size_t i = 0; i < cells; ++i) {
            for (size_t axis = 0; axis < 3; ++axis) {
                normalized[i][axis] = field[i][axis] / sigma;
                const double value = normalized[i][axis];
                components[axis].add(value, value);
                if (!previous.empty()) lag[axis].add(previous[i][axis], value);
            }
            cross[0].add(normalized[i][0], normalized[i][1]);
            cross[1].add(normalized[i][0], normalized[i][2]);
            cross[2].add(normalized[i][1], normalized[i][2]);
        }
        previous.swap(normalized);
        ++step_count;
    }

    void finish(const char *lane) const {
        require(step_count == steps, "unexpected number of thermal intervals");
        constexpr const char *axes[] = {"x", "y", "z"};
        constexpr const char *pairs[] = {"xy", "xz", "yz"};
        std::printf("%s cells=%zu steps=%zu samples_per_axis=%zu sigma=%.9e\n",
                    lane, cells, steps, cells * steps, sigma);
        for (size_t i = 0; i < 3; ++i) {
            const Pair &p = components[i];
            const double n = static_cast<double>(p.n);
            const double mean = p.x / n;
            const double variance = (p.xx - p.x * p.x / n) / (n - 1.0);
            const double cross_r = cross[i].correlation();
            const double lag_r = lag[i].correlation();
            std::printf("%s axis=%s mean/sigma=%+.7f variance/sigma2=%.7f lag1_r=%+.7f\n",
                        lane, axes[i], mean, variance, lag_r);
            std::printf("%s components=%s r=%+.7f\n", lane, pairs[i], cross_r);
            require(std::abs(mean) <= mean_limit &&
                    std::abs(variance - 1.0) <= variance_limit &&
                    std::abs(lag_r) <= correlation_limit &&
                    std::abs(cross_r) <= correlation_limit, "Brown FDT or correlation gate failed");
        }
    }
};

} // namespace thermal_statistics
