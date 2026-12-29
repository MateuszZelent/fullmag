#include "fullmag_fdm.h"
#include "../gpu/cuda/demag/distributed_fft.hpp"

#include <algorithm>
#include <array>
#include <cerrno>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <memory>
#include <stdexcept>
#include <string>
#include <vector>

void run_distributed_heun(int argc, char **argv);

namespace {

constexpr double kMu0 = 1.25663706212e-6;
constexpr double kMs = 8.0e5;
constexpr double kDx = 4.0e-9;
constexpr double kDy = 5.0e-9;
constexpr double kDz = 1.5e-9;
constexpr double kRelativeTolerance = 2.0e-11;

struct Options {
    int requested_gpus = 1;
    int nx = 38;
    int ny = 31;
    int repetitions = 2;
};

struct KernelSpec {
    double center;
    double side;
    int shift_x;
    int shift_y;
};

constexpr std::array<KernelSpec, 6> kKernelSpecs{{
    {0.50, 0.08, 1, 0},
    {0.46, 0.07, 0, 1},
    {0.42, 0.06, 1, 1},
    {0.025, 0.011, 2, 1},
    {0.020, 0.009, 1, 2},
    {0.018, 0.008, 2, 2},
}};

[[noreturn]] void fail(const std::string &message) {
    throw std::runtime_error(message);
}

void require(bool condition, const std::string &message) {
    if (!condition) fail(message);
}

int parse_integer(const std::string &option, const std::string &value) {
    errno = 0;
    char *end = nullptr;
    const long parsed = std::strtol(value.c_str(), &end, 10);
    if (errno != 0 || end == value.c_str() || *end != '\0' ||
        parsed < 0 || parsed > 1000000) {
        fail("invalid integer for " + option + ": " + value);
    }
    return static_cast<int>(parsed);
}

void print_usage(const char *program) {
    std::printf(
        "Usage: %s [--gpus 1|2|4] [--size N] [--repetitions N]\n"
        "       %s --llg --gpus 1|2|4 --nx N --ny N --steps K --warmup W\n"
        "  --size N uses a thin-film grid N x (N-7) x 1 (default 38 x 31).\n"
        "  --gpus 2 or 4 requires those visible, mutually P2P-capable CUDA devices.\n",
        program, program);
}

Options parse_options(int argc, char **argv) {
    Options options;
    for (int i = 1; i < argc; ++i) {
        const std::string arg(argv[i]);
        if (arg == "--help" || arg == "-h") {
            print_usage(argv[0]);
            std::exit(EXIT_SUCCESS);
        }

        std::string name;
        std::string value;
        const auto equals = arg.find('=');
        if (equals != std::string::npos) {
            name = arg.substr(0, equals);
            value = arg.substr(equals + 1);
        } else {
            name = arg;
            if (i + 1 >= argc) fail("missing value for " + name);
            value = argv[++i];
        }

        const int parsed = parse_integer(name, value);
        if (name == "--gpus") {
            if (parsed != 1 && parsed != 2 && parsed != 4) {
                fail("--gpus must be 1, 2, or 4");
            }
            options.requested_gpus = parsed;
        } else if (name == "--size") {
            if (parsed < 16 || parsed > 2048) {
                fail("--size must be between 16 and 2048");
            }
            options.nx = parsed;
            options.ny = parsed - 7;
        } else if (name == "--repetitions") {
            if (parsed < 1) fail("--repetitions must be positive");
            options.repetitions = parsed;
        } else {
            fail("unknown option: " + name);
        }
    }
    return options;
}

uint64_t next_random(uint64_t &state) {
    state ^= state >> 12;
    state ^= state << 25;
    state ^= state >> 27;
    return state * UINT64_C(2685821657736338717);
}

double random_signed(uint64_t &state) {
    const uint64_t value = next_random(state) >> 11;
    return 2.0 * (static_cast<double>(value) / 9007199254740992.0) - 1.0;
}

struct Fixture {
    int nx;
    int ny;
    uint32_t fft_nx;
    uint32_t fft_ny;
    std::vector<double> magnetization;
    std::vector<uint8_t> active_mask;
    std::array<std::vector<double>, 6> spectra;
};

Fixture make_fixture(const Options &options) {
    Fixture fixture{};
    fixture.nx = options.nx;
    fixture.ny = options.ny;
    fixture.fft_nx = static_cast<uint32_t>(2 * options.nx);
    fixture.fft_ny = static_cast<uint32_t>(2 * options.ny);
    const std::size_t cells = static_cast<std::size_t>(options.nx) * options.ny;
    fixture.magnetization.resize(cells * 3);
    fixture.active_mask.resize(cells);

    uint64_t state = UINT64_C(0x9e3779b97f4a7c15);
    std::size_t active_count = 0;
    for (int y = 0; y < options.ny; ++y) {
        for (int x = 0; x < options.nx; ++x) {
            const std::size_t cell = static_cast<std::size_t>(y) * options.nx + x;
            const int pattern = (17 * x + 31 * y + x * y + 11) % 19;
            const bool active = pattern != 0 && !((x == 0) && (y % 3 == 0));
            fixture.active_mask[cell] = active ? 1 : 0;
            active_count += active ? 1u : 0u;

            const double mx = random_signed(state);
            const double my = random_signed(state);
            const double mz = random_signed(state);
            const double norm = std::sqrt(mx * mx + my * my + mz * mz);
            require(std::isfinite(norm) && norm > 0.0, "deterministic magnetization generation failed");
            fixture.magnetization[3 * cell + 0] = mx / norm;
            fixture.magnetization[3 * cell + 1] = my / norm;
            fixture.magnetization[3 * cell + 2] = mz / norm;
        }
    }
    require(active_count > 0 && active_count < cells, "active mask must contain active and inactive cells");

    const uint64_t fft_cells = static_cast<uint64_t>(fixture.fft_nx) * fixture.fft_ny;
    for (auto &spectrum : fixture.spectra) {
        spectrum.assign(static_cast<std::size_t>(2 * fft_cells), 0.0);
    }
    const double two_pi = 2.0 * std::acos(-1.0);
    for (uint32_t ky = 0; ky < fixture.fft_ny; ++ky) {
        for (uint32_t kx = 0; kx < fixture.fft_nx; ++kx) {
            const std::size_t index = static_cast<std::size_t>(ky) * fixture.fft_nx + kx;
            for (std::size_t component = 0; component < kKernelSpecs.size(); ++component) {
                const KernelSpec &spec = kKernelSpecs[component];
                const double phase = two_pi *
                    (static_cast<double>(kx) * spec.shift_x / fixture.fft_nx +
                     static_cast<double>(ky) * spec.shift_y / fixture.fft_ny);
                fixture.spectra[component][2 * index] = spec.center + spec.side * std::cos(phase);
                fixture.spectra[component][2 * index + 1] = 0.0;
            }
        }
    }
    return fixture;
}

struct BackendDeleter {
    void operator()(fullmag_fdm_backend *handle) const {
        if (handle) fullmag_fdm_backend_destroy(handle);
    }
};

std::unique_ptr<fullmag_fdm_backend, BackendDeleter> create_backend(const Fixture &fixture) {
    fullmag_fdm_plan_desc plan{};
    plan.grid = {
        static_cast<uint32_t>(fixture.nx), static_cast<uint32_t>(fixture.ny), 1,
        kDx, kDy, kDz};
    plan.material.saturation_magnetisation = kMs;
    plan.material.exchange_stiffness = 13.0e-12;
    plan.material.damping = 0.5;
    plan.material.gyromagnetic_ratio = 2.211e5;
    plan.precision = FULLMAG_FDM_PRECISION_DOUBLE;
    plan.integrator = FULLMAG_FDM_INTEGRATOR_HEUN;
    plan.enable_demag = 1;
    plan.stats_stride = 1;
    plan.initial_magnetization_xyz = fixture.magnetization.data();
    plan.initial_magnetization_len = fixture.magnetization.size();
    plan.active_mask = fixture.active_mask.data();
    plan.active_mask_len = fixture.active_mask.size();
    plan.demag_kernel_xx_spectrum = fixture.spectra[0].data();
    plan.demag_kernel_yy_spectrum = fixture.spectra[1].data();
    plan.demag_kernel_zz_spectrum = fixture.spectra[2].data();
    plan.demag_kernel_xy_spectrum = fixture.spectra[3].data();
    plan.demag_kernel_xz_spectrum = fixture.spectra[4].data();
    plan.demag_kernel_yz_spectrum = fixture.spectra[5].data();
    plan.demag_kernel_spectrum_len = fixture.spectra[0].size();
    plan.demag_fft_nx = fixture.fft_nx;
    plan.demag_fft_ny = fixture.fft_ny;
    plan.demag_fft_nz = 1;

    std::unique_ptr<fullmag_fdm_backend, BackendDeleter> handle(fullmag_fdm_backend_create(&plan));
    if (!handle) fail("fullmag_fdm_backend_create returned null");
    const char *last_error = fullmag_fdm_backend_last_error(handle.get());
    if (last_error) fail(std::string("backend creation failed: ") + last_error);
    return handle;
}

double sample_magnetization(const Fixture &fixture, int x, int y, int component) {
    if (x < 0 || x >= fixture.nx || y < 0 || y >= fixture.ny) return 0.0;
    const std::size_t cell = static_cast<std::size_t>(y) * fixture.nx + x;
    if (fixture.active_mask[cell] == 0) return 0.0;
    return fixture.magnetization[3 * cell + component];
}

double apply_kernel(const Fixture &fixture, const KernelSpec &spec, int x, int y, int source_component) {
    const double center = spec.center * sample_magnetization(fixture, x, y, source_component);
    const double plus = sample_magnetization(fixture, x - spec.shift_x, y - spec.shift_y, source_component);
    const double minus = sample_magnetization(fixture, x + spec.shift_x, y + spec.shift_y, source_component);
    return center + 0.5 * spec.side * (plus + minus);
}

std::vector<double> direct_expected_field(const Fixture &fixture) {
    const std::size_t cells = static_cast<std::size_t>(fixture.nx) * fixture.ny;
    std::vector<double> result(cells * 3, 0.0);
    for (int y = 0; y < fixture.ny; ++y) {
        for (int x = 0; x < fixture.nx; ++x) {
            const std::size_t cell = static_cast<std::size_t>(y) * fixture.nx + x;
            if (fixture.active_mask[cell] == 0) continue;
            const double hx =
                apply_kernel(fixture, kKernelSpecs[0], x, y, 0) +
                apply_kernel(fixture, kKernelSpecs[3], x, y, 1) +
                apply_kernel(fixture, kKernelSpecs[4], x, y, 2);
            const double hy =
                apply_kernel(fixture, kKernelSpecs[3], x, y, 0) +
                apply_kernel(fixture, kKernelSpecs[1], x, y, 1) +
                apply_kernel(fixture, kKernelSpecs[5], x, y, 2);
            const double hz =
                apply_kernel(fixture, kKernelSpecs[4], x, y, 0) +
                apply_kernel(fixture, kKernelSpecs[5], x, y, 1) +
                apply_kernel(fixture, kKernelSpecs[2], x, y, 2);
            result[3 * cell + 0] = -kMs * hx;
            result[3 * cell + 1] = -kMs * hy;
            result[3 * cell + 2] = -kMs * hz;
        }
    }
    return result;
}

struct Measurement {
    std::string label;
    int devices;
    int parts;
    double seconds_per_field;
    std::vector<double> field;
};

Measurement measure(
    fullmag_fdm_backend *handle, int devices, int parts, int repetitions,
    std::size_t cell_count, const std::string &label)
{
    Measurement result{label, devices, parts, 0.0, std::vector<double>(cell_count * 3)};
    std::string error;
    if (!fullmag::fdm::measure_demag_fft_2d(
            handle, devices, parts, repetitions, result.field.data(),
            result.seconds_per_field, error)) {
        fail(label + " failed" + (error.empty() ? std::string() : ": " + error));
    }
    require(std::isfinite(result.seconds_per_field) && result.seconds_per_field > 0.0,
            label + " returned a non-finite or non-positive time");
    return result;
}

void expect_configuration_error(
    fullmag_fdm_backend *handle, std::size_t cell_count, int parts,
    int repetitions, const std::string &label)
{
    std::vector<double> output(cell_count * 3, 0.0);
    double seconds = 0.0;
    std::string error;
    const bool success = fullmag::fdm::measure_demag_fft_2d(
        handle, 1, parts, repetitions, output.data(), seconds, error);
    require(!success, label + " unexpectedly succeeded");
    require(!error.empty(), label + " did not return an explanatory error");
}

double max_abs(const std::vector<double> &values) {
    double result = 0.0;
    for (double value : values) {
        if (!std::isfinite(value)) fail("field contains NaN or infinity");
        result = std::max(result, std::abs(value));
    }
    return result;
}

double scaled_relative_error(const std::vector<double> &actual, const std::vector<double> &expected) {
    require(actual.size() == expected.size(), "field vector size mismatch");
    double maximum_difference = 0.0;
    for (std::size_t index = 0; index < actual.size(); ++index) {
        if (!std::isfinite(actual[index])) fail("field contains NaN or infinity");
        maximum_difference = std::max(maximum_difference, std::abs(actual[index] - expected[index]));
    }
    return maximum_difference / std::max(1.0, max_abs(expected));
}

double demag_energy(const Fixture &fixture, const std::vector<double> &field) {
    require(field.size() == fixture.magnetization.size(), "energy field size mismatch");
    long double sum = 0.0L;
    const std::size_t cells = static_cast<std::size_t>(fixture.nx) * fixture.ny;
    for (std::size_t cell = 0; cell < cells; ++cell) {
        if (fixture.active_mask[cell] == 0) continue;
        for (int component = 0; component < 3; ++component) {
            sum += static_cast<long double>(kMs) *
                   fixture.magnetization[3 * cell + component] * field[3 * cell + component];
        }
    }
    const long double volume = static_cast<long double>(kDx) * kDy * kDz;
    return static_cast<double>(-0.5L * kMu0 * volume * sum);
}

void verify_field(const Measurement &measurement, const Fixture &fixture, const std::vector<double> &expected) {
    const double error = scaled_relative_error(measurement.field, expected);
    if (error > kRelativeTolerance) {
        std::fprintf(stderr, "field error %.12e\n", error);
        fail(measurement.label + " disagrees with direct spatial oracle: scaled max error=" +
             std::to_string(error));
    }
    const double actual_energy = demag_energy(fixture, measurement.field);
    const double expected_energy = demag_energy(fixture, expected);
    require(std::isfinite(actual_energy) && actual_energy > 0.0,
            measurement.label + " produced non-finite or non-positive demag energy");
    const double energy_error = std::abs(actual_energy - expected_energy) /
        std::max(std::abs(expected_energy), 1.0e-30);
    if (energy_error > 4.0 * kRelativeTolerance) {
        fail(measurement.label + " disagrees with direct energy: relative error=" +
             std::to_string(energy_error));
    }
    std::printf(
        "PASS %-20s devices=%d parts=%d time=%.6g s/field field_rel=%.3e energy=%.9g J\n",
        measurement.label.c_str(), measurement.devices, measurement.parts,
        measurement.seconds_per_field, error, actual_energy);
}

struct DeviceOverride {
    DeviceOverride() { fullmag_fdm_set_thread_cuda_device(0); }
    ~DeviceOverride() { fullmag_fdm_set_thread_cuda_device(-1); }
};

} // namespace

int main(int argc, char **argv) {
    try {
        const bool llg = argc > 1 && std::string(argv[1]) == "--llg";
        const Options options = llg ? Options{} : parse_options(argc, argv);
        if (!fullmag_fdm_is_available()) {
            fail("no CUDA device is available; refusing to skip or use a CPU fallback");
        }

        DeviceOverride device_override;
        if (llg || argc == 1) run_distributed_heun(argc, argv);
        if (llg) return EXIT_SUCCESS;
        const Fixture fixture = make_fixture(options);
        const std::size_t cell_count = static_cast<std::size_t>(fixture.nx) * fixture.ny;
        auto handle = create_backend(fixture);
        const std::vector<double> expected = direct_expected_field(fixture);

        expect_configuration_error(handle.get(), cell_count, 0, 1, "parts=0");
        expect_configuration_error(handle.get(), cell_count, 1, 0, "repetitions=0");
        std::puts("PASS invalid distributed FFT configurations fail closed");

        std::vector<Measurement> measurements;
        if (options.requested_gpus > 1) {
            measurements.push_back(measure(
                handle.get(), options.requested_gpus, options.requested_gpus,
                options.repetitions, cell_count, "requested multi-GPU"));
        }
        measurements.push_back(measure(
            handle.get(), 1, 1, options.repetitions, cell_count, "native 1/1"));
        measurements.push_back(measure(
            handle.get(), 1, 2, options.repetitions, cell_count, "local 1/2"));
        measurements.push_back(measure(
            handle.get(), 1, 4, options.repetitions, cell_count, "local 1/4"));
        if (options.requested_gpus == 4) {
            measurements.push_back(measure(
                handle.get(), 2, 2, options.repetitions, cell_count, "distributed 2/2"));
        }

        for (const Measurement &measurement : measurements) {
            verify_field(measurement, fixture, expected);
        }
        const Measurement &native = measurements[options.requested_gpus > 1 ? 1 : 0];
        for (const Measurement &measurement : measurements) {
            const double error = scaled_relative_error(measurement.field, native.field);
            std::printf("COMPARE %s native_field_rel=%.3e native_time_ratio=%.5g\n",
                        measurement.label.c_str(), error,
                        native.seconds_per_field / measurement.seconds_per_field);
            if (error > kRelativeTolerance) {
                fail(measurement.label + " differs from native 1/1 path: scaled max error=" +
                     std::to_string(error));
            }
        }

        std::printf(
            "PASS thin-film %dx%dx1, six Hermitian spectra, deterministic seed, active mask\n",
            fixture.nx, fixture.ny);
        return EXIT_SUCCESS;
    } catch (const std::exception &error) {
        std::fprintf(stderr, "FAIL: %s\n", error.what());
        return EXIT_FAILURE;
    }
}
