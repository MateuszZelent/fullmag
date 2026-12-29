// End-to-end FP64 Heun qualification. No production planner or C ABI changes.
#include "../gpu/cuda/demag/distributed_fft.hpp"
#include "kernels.hpp"

#include <algorithm>
#include <array>
#include <charconv>
#include <chrono>
#include <cmath>
#include <cstdio>
#include <cstring>
#include <memory>
#include <set>
#include <stdexcept>
#include <string>
#include <vector>

namespace {

using namespace fullmag::fdm;
constexpr double dt = 1e-14;
constexpr double dx = 4e-9, dy = 5e-9, dz = 1.5e-9;
using Spectra = std::array<std::vector<double>, 6>;

void require(bool ok, const std::string &message) {
    if (!ok) throw std::runtime_error(message);
}

void cuda_check(cudaError_t status, const char *what) {
    if (status != cudaSuccess)
        throw std::runtime_error(std::string(what) + ": " + cudaGetErrorString(status));
}

struct Case {
    int devices = 1, nx = 38, ny = 31, steps = 5, warmup = 2;
};

Case parse_case(int argc, char **argv) {
    Case c;
    std::set<std::string> seen;
    for (int i = 2; i < argc; i += 2) {
        const std::string key = argv[i];
        require(i + 1 < argc && seen.insert(key).second, "missing or repeated " + key);
        int value = 0;
        const char *end = argv[i + 1] + std::strlen(argv[i + 1]);
        const auto result = std::from_chars(argv[i + 1], end, value);
        require(result.ec == std::errc{} && result.ptr == end, "expected integer " + key);
        if (key == "--gpus") c.devices = value;
        else if (key == "--nx") c.nx = value;
        else if (key == "--ny") c.ny = value;
        else if (key == "--steps") c.steps = value;
        else if (key == "--warmup") c.warmup = value;
        else throw std::runtime_error("unknown LLG option " + key);
    }
    require(c.devices == 1 || c.devices == 2 || c.devices == 4, "expected 1, 2 or 4 GPUs");
    require(c.nx >= 16 && c.nx <= 2048 && c.ny >= 16 && c.ny <= 2048, "expected dimensions 16..2048");
    require(c.steps > 0 && c.steps <= 10000 && c.warmup >= 0 && c.warmup <= 10000,
            "expected 1..10000 steps and 0..10000 warmup steps");
    return c;
}

// Generate the test tensor once, outside both solves. The regular create
// path still requires all six full complex spectra, including redundant kx.
Spectra newell_fixture(const Case &c) {
    auto scratch = std::make_unique<Context>();
    auto &ctx = *scratch;
    ctx.nx = c.nx; ctx.ny = c.ny; ctx.nz = 1;
    ctx.dx = dx; ctx.dy = dy; ctx.dz = dz;
    ctx.precision = FULLMAG_FDM_PRECISION_DOUBLE;
    ctx.thin_film_2d_demag = true;
    const int px = ctx.fft_nx = 2 * c.nx;
    const int py = ctx.fft_ny = 2 * c.ny;
    ctx.fft_nz = 1;
    const size_t half = c.nx + 1;
    const size_t count = half * py;
    struct Allocation {
        Context &ctx;
        cufftDoubleComplex *data;
        ~Allocation() { if (data) context_gpu_workspace_cuda_free(ctx, data); }
    } buffer{ctx, nullptr};
    cuda_check(context_gpu_workspace_cuda_malloc(
        ctx, &buffer.data, 6 * count * sizeof(*buffer.data)), "allocate fixture tensor");
    auto *p = buffer.data;
    ctx.demag_kernel = {p, p + count, p + 2 * count, p + 3 * count, p + 4 * count, p + 5 * count};
    launch_newell_compute_spectra_fp64(ctx);
    require(ctx.last_error.empty() && ctx.has_demag_tensor_kernel, "Newell fixture: " + ctx.last_error);
    Spectra result;
    std::vector<cufftDoubleComplex> packed(count);
    for (size_t a = 0; a < result.size(); ++a) {
        cuda_check(fullmag_fdm_receipt_cuda_memcpy(ctx, packed.data(), p + a * count,
                   count * sizeof(*p), cudaMemcpyDeviceToHost), "read fixture spectrum");
        auto &out = result[a];
        out.resize(2 * size_t(px) * py);
        for (int y = 0; y < py; ++y) {
            for (int x = 0; x < px; ++x) {
                const bool mirror = x > px / 2;
                const auto z = mirror ? packed[((py - y) % py) * half + (px - x)]
                                      : packed[y * half + x];
                if (!std::isfinite(z.x) || !std::isfinite(z.y))
                    throw std::runtime_error("non-finite Newell tensor");
                const size_t i = 2 * (size_t(y) * px + x);
                out[i] = z.x;
                out[i + 1] = mirror ? -z.y : z.y;
            }
        }
    }
    return result;
}

std::vector<double> initial_state(const Case &c) {
    std::vector<double> m(3 * size_t(c.nx) * c.ny);
    for (int y = 0; y < c.ny; ++y) {
        for (int x = 0; x < c.nx; ++x) {
            const size_t i = 3 * (size_t(y) * c.nx + x);
            const double b = 0.21 * std::sin(0.13 * x + 0.09 * y);
            const double d = 0.12 * std::cos(0.17 * y - 0.11 * x);
            m[i] = 1.0 / std::sqrt(1.0 + b * b + d * d);
            m[i + 1] = b * m[i];
            m[i + 2] = d * m[i];
        }
    }
    return m;
}

using Handle = std::unique_ptr<fullmag_fdm_backend, decltype(&fullmag_fdm_backend_destroy)>;

Handle make_handle(const Case &c, const Spectra &k, const std::vector<double> &initial) {
    fullmag_fdm_plan_desc plan{};
    plan.grid = {uint32_t(c.nx), uint32_t(c.ny), 1, dx, dy, dz};
    plan.material.saturation_magnetisation = 8.0e5;
    plan.material.exchange_stiffness = 13e-12;
    plan.material.damping = 0.02;
    plan.material.gyromagnetic_ratio = 2.211e5;
    plan.precision = FULLMAG_FDM_PRECISION_DOUBLE;
    plan.integrator = FULLMAG_FDM_INTEGRATOR_HEUN;
    plan.enable_exchange = 1;
    plan.enable_demag = 1;
    plan.has_external_field = 1;
    plan.external_field_am[1] = 16000;
    plan.external_field_am[2] = 4000;
    plan.stats_mode = FULLMAG_FDM_STATS_NONE;
    plan.stats_stride = 1;
    plan.initial_magnetization_xyz = initial.data();
    plan.initial_magnetization_len = initial.size();
    plan.demag_kernel_xx_spectrum = k[0].data();
    plan.demag_kernel_yy_spectrum = k[1].data();
    plan.demag_kernel_zz_spectrum = k[2].data();
    plan.demag_kernel_xy_spectrum = k[3].data();
    plan.demag_kernel_xz_spectrum = k[4].data();
    plan.demag_kernel_yz_spectrum = k[5].data();
    plan.demag_kernel_spectrum_len = k[0].size();
    plan.demag_fft_nx = 2 * c.nx;
    plan.demag_fft_ny = 2 * c.ny;
    plan.demag_fft_nz = 1;
    Handle handle(fullmag_fdm_backend_create(&plan), fullmag_fdm_backend_destroy);
    require(bool(handle), "null Heun backend");
    if (const char *why = fullmag_fdm_backend_last_error(handle.get()))
        throw std::runtime_error(std::string("Heun setup: ") + why);
    return handle;
}

struct Result {
    std::vector<double> m, h;
    fullmag_fdm_step_stats stats{};
    double seconds = 0;
    uint64_t demag = 0, distributed = 0;
    int pairs = 0;
};

double scaled_error(const std::vector<double> &a, const std::vector<double> &b) {
    double scale = 1, error = 0;
    require(a.size() == b.size() && !a.empty(), "incompatible fields");
    for (size_t i = 0; i < a.size(); ++i) {
        if (!std::isfinite(a[i]) || !std::isfinite(b[i])) throw std::runtime_error("non-finite field");
        scale = std::max(scale, std::abs(b[i]));
        error = std::max(error, std::abs(a[i] - b[i]));
    }
    return error / scale;
}

Result integrate(const Case &c, const Spectra &k, const std::vector<double> &initial,
                 int devices, int parts, bool smoke) {
    auto handle = make_handle(c, k, initial);
    auto &ctx = *reinterpret_cast<Context *>(handle.get());
    Result r;
    std::string error;
    if (smoke) {
        require(!enable_distributed_heun_2d(handle.get(), 2, 4, error) && !error.empty() &&
                !ctx.distributed_fft_2d, "accepted mismatched device and partition counts");
    }
    if (parts > 1) {
        if (!enable_distributed_heun_2d(handle.get(), devices, parts, error))
            throw std::runtime_error(error);
        r.pairs = ctx.distributed_fft_peer_pairs;
        require(r.pairs == devices * (devices - 1), "incomplete peer access matrix");
        if (smoke) {
            require(!enable_distributed_heun_2d(handle.get(), devices, parts, error),
                    "replaced a live distributed plan");
            require(fullmag_fdm_backend_set_integrator_v1(handle.get(), FULLMAG_FDM_INTEGRATOR_RK4)
                    == FULLMAG_FDM_ERR_INVALID, "changed distributed integrator");
        }
    }
    const auto *installed = ctx.distributed_fft_2d;
    auto advance = [&](int count) {
        for (int i = 0; i < count; ++i) {
            if (fullmag_fdm_backend_step(handle.get(), dt, &r.stats) != FULLMAG_FDM_OK)
                throw std::runtime_error("Heun step: " + ctx.last_error);
        }
        cuda_check(cudaDeviceSynchronize(), "complete Heun steps");
    };
    advance(c.warmup);
    const auto &cache = ctx.endpoint_field_cache;
    const auto demag = cache.demag_evaluation_count;
    const auto exchange = cache.exchange_evaluation_count;
    const auto distributed = ctx.distributed_fft_evaluations;
    using Clock = std::chrono::steady_clock;
    const auto start = Clock::now();
    advance(c.steps);
    r.seconds = std::chrono::duration<double>(Clock::now() - start).count() / c.steps;
    r.demag = cache.demag_evaluation_count - demag;
    r.distributed = ctx.distributed_fft_evaluations - distributed;
    require(r.seconds > 0 && std::isfinite(r.seconds), "invalid step duration");
    require(r.demag == 2 * uint64_t(c.steps) && r.distributed == (parts > 1 ? r.demag : 0) &&
            cache.exchange_evaluation_count - exchange == r.demag,
            "expected one exchange and one requested demag per Heun stage");
    require(ctx.gpu_workspace_accounting_valid && ctx.gpu_workspace_step_device_allocation_count == 0 &&
            ctx.gpu_workspace_step_fft_plan_creation_count == 0 && ctx.distributed_fft_2d == installed,
            "Heun recreated a plan or allocated device memory in a step");
    const auto total = uint64_t(c.steps + c.warmup);
    require(r.stats.step == total && std::abs(r.stats.time_seconds - total * dt) < 1e-10 * total * dt,
            "incorrect Heun acceptance count or physical time");
    if (smoke)
        require(!enable_distributed_heun_2d(handle.get(), 1, 2, error),
                "accepted late distributed setup");

    // Diagnostics and all host field transfers are outside the timed interval.
    const fullmag_fdm_stats_policy_v1 full{
        FULLMAG_FDM_STATS_POLICY_ABI_V1, sizeof(fullmag_fdm_stats_policy_v1),
        FULLMAG_FDM_STATS_FULL, 1, 0};
    if (fullmag_fdm_backend_set_stats_policy_v1(handle.get(), &full) != FULLMAG_FDM_OK ||
        fullmag_fdm_backend_snapshot_stats(handle.get(), &r.stats) != FULLMAG_FDM_OK)
        throw std::runtime_error("Heun snapshot: " + ctx.last_error);
    auto read = [&](fullmag_fdm_observable observable, std::vector<double> &field) {
        field.resize(initial.size());
        if (fullmag_fdm_backend_copy_field_f64(handle.get(), observable, field.data(),
                                               field.size()) != FULLMAG_FDM_OK)
            throw std::runtime_error("Heun readback: " + ctx.last_error);
    };
    read(FULLMAG_FDM_OBSERVABLE_M, r.m);
    read(FULLMAG_FDM_OBSERVABLE_H_DEMAG, r.h);
    require(scaled_error(r.m, initial) > 1e-10, "magnetization did not evolve");
    for (size_t i = 0; i < r.m.size(); i += 3) {
        const double x = r.m[i], y = r.m[i+1], z = r.m[i+2];
        if (std::abs(x*x + y*y + z*z - 1) > 2e-12)
            throw std::runtime_error("magnetization not normalized");
    }
    require(ctx.last_error.empty() && r.stats.demag_energy_joules > 0 && r.stats.exchange_energy_joules > 0 &&
            r.stats.max_torque_Apm > 0, "missing demag, exchange or torque");
    return r;
}

double relative(double value, double reference) {
    require(std::isfinite(value) && std::isfinite(reference), "non-finite diagnostic");
    return std::abs(value - reference) / std::max(std::abs(reference), 1e-30);
}

void report(const Case &c, int parts, const Result &r, const Result &ref,
            const std::string &bus_ids, bool smoke) {
    const double m = scaled_error(r.m, ref.m), h = scaled_error(r.h, ref.h);
    const auto &a = r.stats, &b = ref.stats;
    const double energy = std::max({
        relative(a.demag_energy_joules, b.demag_energy_joules),
        relative(a.exchange_energy_joules, b.exchange_energy_joules),
        relative(a.external_energy_joules, b.external_energy_joules),
        relative(a.total_energy_joules, b.total_energy_joules)});
    const double torque = relative(a.max_torque_Apm, b.max_torque_Apm);
    require(m <= 2e-10 && h <= 2e-10 && energy <= 2e-9 && torque <= 2e-9,
            "distributed LLG endpoint differs from one GPU");
    if (smoke) {
        std::printf("PASS Heun %dx%d GPUs=1 parts=%d steps=%d demag=%llu distributed=%llu "
                    "m=%.3e H=%.3e energy=%.3e torque=%.3e\n", c.nx, c.ny, parts, c.steps,
                    (unsigned long long)r.demag, (unsigned long long)r.distributed, m, h, energy, torque);
        return;
    }
    std::printf(
        "LLG_JSON {\"schema\":1,\"backend\":\"cuda\",\"precision\":\"fp64\",\"integrator\":\"heun\","
        "\"gpus\":%d,\"parts\":%d,\"nx\":%d,\"ny\":%d,\"steps\":%d,\"warmup\":%d,"
        "\"seconds_per_step\":%.17g,\"demag_evaluations\":%llu,\"distributed_evaluations\":%llu,"
        "\"p2p_pairs\":%d,\"m_error\":%.17g,\"field_error\":%.17g,\"energy_error\":%.17g,"
        "\"torque_error\":%.17g,\"pci_bus_ids\":[%s],\"validated\":true}\n",
        c.devices, parts, c.nx, c.ny, c.steps, c.warmup, r.seconds,
        (unsigned long long)r.demag, (unsigned long long)r.distributed, r.pairs,
        m, h, energy, torque, bus_ids.c_str());
}

} // namespace

void run_distributed_heun(int argc, char **argv) {
    const Case c = parse_case(argc, argv);
    const bool smoke = argc == 1;
    cuda_check(cudaSetDevice(0), "select primary CUDA device");
    std::set<std::string> buses;
    std::string bus_ids;
    for (int i = 0; i < c.devices; ++i) {
        char bus[32]{};
        cuda_check(cudaDeviceGetPCIBusId(bus, sizeof(bus), i), "identify requested CUDA device");
        require(buses.insert(bus).second, "requested GPUs share the same physical PCI bus ID");
        if (i) bus_ids += ',';
        bus_ids += std::string("\"") + bus + "\"";
    }
    const auto initial = initial_state(c);
    const auto kernel = newell_fixture(c);
    const auto reference = integrate(c, kernel, initial, 1, 1, smoke);
    if (smoke || c.devices == 1) report(c, 1, reference, reference, bus_ids, smoke);
    if (smoke) {
        for (int parts : {2, 4})
            report(c, parts, integrate(c, kernel, initial, 1, parts, true), reference, bus_ids, true);
    } else if (c.devices > 1) {
        report(c, c.devices, integrate(c, kernel, initial, c.devices, c.devices, false),
               reference, bus_ids, false);
    }
}
