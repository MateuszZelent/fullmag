/*
 * thermal_brown_contract.cpp - native FEM Brown thermal-field contract tests.
 *
 * The Brown field is a stochastic effective-field contribution in A/m. The
 * module owns the per-node sigma formula, buffer lifecycle, refresh cache, and
 * additive H_eff semantics. It must not apply gamma, damping, or torque factors
 * beyond the Brown sigma expression itself.
 */

#include "context.hpp"
#include "cpu/mfem/interactions/thermal_brown.hpp"
#if FULLMAG_HAS_CUDA_RUNTIME
#include "gpu/cuda/interactions/thermal/thermal_kernels.hpp"
#endif

#include <algorithm>
#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <filesystem>
#include <fstream>
#include <sstream>
#include <string>
#include <vector>

namespace {

constexpr double kPiTest = 3.14159265358979323846;
constexpr double kMu0Test = 4.0e-7 * kPiTest;
constexpr double kBTest = 1.380649e-23;

void check(bool condition, const char *msg) {
    if (!condition) {
        std::fprintf(stderr, "FAIL: %s\n", msg);
        std::exit(1);
    }
}

std::string read_text_file(const std::filesystem::path &path) {
    std::ifstream in(path);
    if (!in) {
        std::fprintf(stderr, "FAIL: unable to read %s\n", path.string().c_str());
        std::exit(1);
    }
    std::ostringstream buffer;
    buffer << in.rdbuf();
    return buffer.str();
}

std::filesystem::path fem_source_root() {
    const std::filesystem::path this_file(__FILE__);
    if (this_file.is_absolute()) {
        return this_file.parent_path().parent_path();
    }
    return std::filesystem::current_path() / this_file.parent_path().parent_path();
}

void thermal_brown_responsibilities_are_owned_by_separate_modules() {
    const std::filesystem::path root = fem_source_root();
    const std::string context = read_text_file(root / "src" / "context.cpp");
    const std::string aggregate =
        read_text_file(root / "cpu" / "mfem" / "interactions" / "thermal_brown.cpp");
    const std::string aggregate_header =
        read_text_file(root / "cpu" / "mfem" / "interactions" / "thermal_brown.hpp");
    const std::string sigma =
        read_text_file(root / "cpu" / "mfem" / "interactions" / "thermal_brown_sigma.cpp");
    const std::string sigma_header =
        read_text_file(root / "cpu" / "mfem" / "interactions" / "thermal_brown_sigma.hpp");
    const std::string sampler =
        read_text_file(root / "cpu" / "mfem" / "interactions" / "thermal_brown_sampler.cpp");
    const std::string sampler_header =
        read_text_file(root / "cpu" / "mfem" / "interactions" / "thermal_brown_sampler.hpp");
    const std::string field =
        read_text_file(root / "cpu" / "mfem" / "interactions" / "thermal_brown_field.cpp");
    const std::string field_header =
        read_text_file(root / "cpu" / "mfem" / "interactions" / "thermal_brown_field.hpp");

    const char *sigma_symbol = "double thermal_brown_sigma(";
    const char *refresh_symbol = "void refresh_thermal_brown_field(";
    const char *add_symbol = "void add_thermal_brown_field(";
    const char *plan_symbol = "void initialize_thermal_brown_plan_fields(";

    check(
        aggregate.find(sigma_symbol) == std::string::npos,
        "Brown sigma formula must not be defined in thermal_brown.cpp");
    check(
        aggregate.find(refresh_symbol) == std::string::npos,
        "Brown refresh/sampling must not be defined in thermal_brown.cpp");
    check(
        aggregate.find(add_symbol) == std::string::npos,
        "Brown H_eff addition must not be defined in thermal_brown.cpp");
    check(
        context.find("ctx.thermal_brown.temperature = plan.temperature") == std::string::npos,
        "Context must not own Brown temperature plan import");
    check(
        context.find("ctx.thermal_brown.seed = plan.thermal_seed") == std::string::npos,
        "Context must not own Brown thermal seed plan import");
    check(
        aggregate.find(plan_symbol) != std::string::npos,
        "Brown plan import must be defined in thermal_brown.cpp");
    check(
        sigma.find(sigma_symbol) != std::string::npos,
        "Brown sigma formula must be defined in thermal_brown_sigma.cpp");
    check(
        sampler.find(refresh_symbol) != std::string::npos,
        "Brown refresh/sampling must be defined in thermal_brown_sampler.cpp");
    check(
        field.find(add_symbol) != std::string::npos,
        "Brown H_eff addition must be defined in thermal_brown_field.cpp");
    check(
        sigma_header.find("Compute the Brown thermal-field standard deviation") !=
            std::string::npos,
        "Brown sigma header must document its physical contract");
    check(
        sigma_header.find("does not sample RNG state or add H_therm to H_eff") !=
            std::string::npos,
        "Brown sigma header must document its non-owning sampling/add boundary");
    check(
        sampler_header.find("Refresh the Brown thermal field") != std::string::npos,
        "Brown sampler header must document its physical contract");
    check(
        sampler_header.find("does not define the sigma formula or add H_therm to H_eff") !=
            std::string::npos,
        "Brown sampler header must document its non-owning sigma/add boundary");
    check(
        field_header.find("Add the current Brown thermal field") != std::string::npos,
        "Brown field header must document its physical contract");
    check(
        field_header.find("does not sample RNG state or compute Brown sigma") !=
            std::string::npos,
        "Brown field header must document its non-owning sampling/sigma boundary");
    check(
        aggregate_header.find("Initialize Brown thermal plan fields") != std::string::npos,
        "Brown aggregate header must document plan-field initialization ownership");
    check(
        aggregate_header.find("does not define") != std::string::npos,
        "Brown aggregate header must document its non-owning boundary");
    check(
        aggregate_header.find("Brown sigma") != std::string::npos,
        "Brown aggregate header must mention sigma ownership");
    check(
        aggregate_header.find("refresh sampling") != std::string::npos,
        "Brown aggregate header must document that sampling is not owned by the aggregate");
    check(
        aggregate_header.find("H_eff") != std::string::npos,
        "Brown aggregate header must mention H_eff ownership");
    check(
        aggregate_header.find("addition") != std::string::npos,
        "Brown aggregate header must document that field addition is not owned by the aggregate");
    check(
        aggregate_header.find("thermal_brown_sigma.*") != std::string::npos,
        "Brown aggregate header must name the sigma owner");
    check(
        aggregate_header.find("thermal_brown_sampler.*") != std::string::npos,
        "Brown aggregate header must name the sampler owner");
    check(
        aggregate_header.find("thermal_brown_field.*") != std::string::npos,
        "Brown aggregate header must name the field-add owner");
}

void thermal_brown_source_files_document_module_boundaries() {
    const std::filesystem::path root = fem_source_root();
    const std::string aggregate =
        read_text_file(root / "cpu" / "mfem" / "interactions" / "thermal_brown.cpp");
    const std::string sigma =
        read_text_file(root / "cpu" / "mfem" / "interactions" / "thermal_brown_sigma.cpp");
    const std::string sampler =
        read_text_file(root / "cpu" / "mfem" / "interactions" / "thermal_brown_sampler.cpp");
    const std::string field =
        read_text_file(root / "cpu" / "mfem" / "interactions" / "thermal_brown_field.cpp");

    check(
        aggregate.find("Brown thermal aggregate source contract") != std::string::npos,
        "Brown aggregate source file must document its source contract");
    check(
        aggregate.find("does not define sigma, sampling/cache, or H_eff addition") !=
            std::string::npos,
        "Brown aggregate source file must document its non-owning boundary");
    check(
        sigma.find("Brown thermal sigma source contract") != std::string::npos,
        "Brown sigma source file must document its source contract");
    check(
        sigma.find("does not sample RNG state or add H_therm to H_eff") !=
            std::string::npos,
        "Brown sigma source file must document its non-owning sampling/add boundary");
    check(
        sampler.find("Brown thermal sampler source contract") != std::string::npos,
        "Brown sampler source file must document its source contract");
    check(
        sampler.find("does not define the sigma formula or add H_therm to H_eff") !=
            std::string::npos,
        "Brown sampler source file must document its non-owning sigma/add boundary");
    check(
        field.find("Brown thermal field-add source contract") != std::string::npos,
        "Brown field-add source file must document its source contract");
    check(
        field.find("does not sample RNG state or compute Brown sigma") != std::string::npos,
        "Brown field-add source file must document its non-owning sampling/sigma boundary");
}

void thermal_brown_gamma_convention_is_documented() {
    const std::filesystem::path root = fem_source_root();
    const std::string sigma =
        read_text_file(root / "cpu" / "mfem" / "interactions" / "thermal_brown_sigma.cpp");
    const std::string sigma_header =
        read_text_file(root / "cpu" / "mfem" / "interactions" / "thermal_brown_sigma.hpp");
    const std::string physics =
        read_text_file(root.parent_path().parent_path() /
                       "docs" / "physics" / "fem_thermal_brown.md");

    for (const std::string *text : {&sigma, &sigma_header, &physics}) {
        check(
            text->find("bare gamma_mu0") != std::string::npos,
            "Brown thermal sigma docs must say gyromagnetic_ratio is bare gamma_mu0");
        check(
            text->find("not gamma_bar") != std::string::npos,
            "Brown thermal sigma docs must reject passing the damped gamma_bar convention");
    }
}

void thermal_brown_runtime_state_is_owned_by_sampler_module() {
    const std::filesystem::path root = fem_source_root();
    const std::string context_header = read_text_file(root / "include" / "context.hpp");
    const std::string sampler_header =
        read_text_file(root / "cpu" / "mfem" / "interactions" / "thermal_brown_sampler.hpp");

    check(
        sampler_header.find("struct ThermalBrownRuntimeState") != std::string::npos,
        "Brown thermal runtime state must be declared by thermal_brown_sampler.hpp");
    check(
        sampler_header.find("double temperature") != std::string::npos,
        "Brown thermal runtime state must own the temperature plan field");
    check(
        sampler_header.find("uint64_t seed") != std::string::npos,
        "Brown thermal runtime state must own the RNG seed plan field");
    check(
        sampler_header.find("double sigma") != std::string::npos,
        "Brown thermal runtime state must own the sigma diagnostic");
    check(
        sampler_header.find("double last_refresh_time") != std::string::npos,
        "Brown thermal runtime state must own the refresh-time cache");
    check(
        sampler_header.find("double last_refresh_dt") != std::string::npos,
        "Brown thermal runtime state must own the refresh-dt cache");
    check(
        sampler_header.find("std::vector<double> h_xyz") != std::string::npos,
        "Brown thermal runtime state must own the sampled H field buffer");
    check(
        sampler_header.find("std::vector<double> xi_xyz") != std::string::npos,
        "Brown thermal runtime state must own the raw unit-normal draw");
    check(
        sampler_header.find("accepted_interval_index") != std::string::npos,
        "Brown thermal runtime state must own the accepted interval index");
    check(
        context_header.find("ThermalBrownRuntimeState thermal_brown") != std::string::npos,
        "Context must store Brown thermal runtime state through the sampler owner");
    check(
        context_header.find("double thermal_sigma") == std::string::npos,
        "Context must not own flat Brown thermal sigma state");
    check(
        context_header.find("last_thermal_refresh_time") == std::string::npos,
        "Context must not own flat Brown thermal refresh-time cache");
    check(
        context_header.find("last_thermal_refresh_dt") == std::string::npos,
        "Context must not own flat Brown thermal refresh-dt cache");
    check(
        context_header.find("h_therm_xyz") == std::string::npos,
        "Context must not own flat Brown thermal field buffer");
    check(
        context_header.find("double temperature") == std::string::npos,
        "Context must not own a flat Brown temperature plan field");
    check(
        context_header.find("uint64_t thermal_seed") == std::string::npos,
        "Context must not own a flat Brown RNG seed plan field");
}

void check_near(double actual, double expected, double tol, const char *msg) {
    if (std::fabs(actual - expected) > tol) {
        std::fprintf(
            stderr,
            "FAIL: %s: expected %.17g, got %.17g\n",
            msg,
            expected,
            actual);
        std::exit(1);
    }
}

void sigma_formula_matches_brown_field_contract() {
    const double temperature = 300.0;
    const double alpha = 1.0;
    const double gamma_red = 2.211e5;
    const double ms = 800e3;
    const double volume = 2.0e-27;
    const double dt = 5.0e-13;

    const double expected = std::sqrt(
        2.0 * alpha * kBTest * temperature /
        (gamma_red * kMu0Test * ms * volume * dt));
    check_near(
        fullmag::fem::thermal_brown_sigma(
            temperature,
            alpha,
            gamma_red,
            ms,
            volume,
            dt),
        expected,
        expected * 1e-12,
        "Brown sigma formula");

    check_near(
        fullmag::fem::thermal_brown_sigma(0.0, alpha, gamma_red, ms, volume, dt),
        0.0,
        0.0,
        "zero temperature sigma");
    check_near(
        fullmag::fem::thermal_brown_sigma(temperature, 0.0, gamma_red, ms, volume, dt),
        0.0,
        0.0,
        "zero damping sigma");
    check_near(
        fullmag::fem::thermal_brown_sigma(temperature, alpha, gamma_red, ms, volume, 0.0),
        0.0,
        0.0,
        "zero dt sigma");
}

void configure_thermal_context(fullmag::fem::Context &ctx) {
    ctx.mesh.n_nodes = 2;
    ctx.thermal_brown.temperature = 300.0;
    ctx.adaptive_dt.current_dt = 2.0e-12;
    ctx.state.current_time = 5.0e-9;
    ctx.thermal_brown.seed = 1234;
    ctx.material_fields.material.damping = 0.1;
    ctx.material_fields.material.gyromagnetic_ratio = 2.211e5;
    ctx.material_fields.material.saturation_magnetisation = 800e3;
    ctx.mesh.node_volumes = {1.0e-27, 4.0e-27};
    ctx.material_fields.alpha_field = {0.1, 0.2};
    ctx.material_fields.Ms_field = {800e3, 400e3};
    ctx.mesh.magnetic_node_mask = {1u, 0u};
}

void refresh_uses_per_node_sigma_mask_and_cache() {
    fullmag::fem::Context ctx;
    configure_thermal_context(ctx);

    fullmag::fem::initialize_thermal_brown_field(ctx);
    check(ctx.thermal_brown.h_xyz.size() == 6u, "thermal field buffer size");

    fullmag::fem::refresh_thermal_brown_field(ctx);

    const double expected_sigma = fullmag::fem::thermal_brown_sigma(
        ctx.thermal_brown.temperature,
        ctx.material_fields.alpha_field[0],
        ctx.material_fields.material.gyromagnetic_ratio,
        ctx.material_fields.Ms_field[0],
        ctx.mesh.node_volumes[0],
        ctx.adaptive_dt.current_dt);
    check_near(
        ctx.thermal_brown.sigma,
        expected_sigma,
        expected_sigma * 1e-12,
        "thermal sigma diagnostic stores max active-node sigma");
    check_near(ctx.thermal_brown.last_refresh_time, ctx.state.current_time, 0.0, "thermal time cache");
    check_near(ctx.thermal_brown.last_refresh_dt, ctx.adaptive_dt.current_dt, 0.0, "thermal dt cache");

    check_near(ctx.thermal_brown.h_xyz[3], 0.0, 0.0, "nonmagnetic thermal Hx");
    check_near(ctx.thermal_brown.h_xyz[4], 0.0, 0.0, "nonmagnetic thermal Hy");
    check_near(ctx.thermal_brown.h_xyz[5], 0.0, 0.0, "nonmagnetic thermal Hz");

    const auto first_refresh = ctx.thermal_brown.h_xyz;
    fullmag::fem::refresh_thermal_brown_field(ctx);
    check(ctx.thermal_brown.h_xyz == first_refresh, "same time/dt thermal refresh is cached");
}

void seeded_replay_is_deterministic_for_same_time_and_dt() {
    fullmag::fem::Context first;
    configure_thermal_context(first);
    fullmag::fem::Context replay;
    configure_thermal_context(replay);

    fullmag::fem::refresh_thermal_brown_field(first);
    fullmag::fem::refresh_thermal_brown_field(replay);

    check(
        replay.thermal_brown.h_xyz == first.thermal_brown.h_xyz,
        "fixed Brown seed and accepted time/dt must replay the same thermal field");
    check_near(
        replay.thermal_brown.sigma,
        first.thermal_brown.sigma,
        0.0,
        "fixed Brown seed replay keeps the same sigma diagnostic");
}

void seeded_stream_separates_seed_and_interval_roles() {
    std::vector<std::vector<double>> draws;
    for (uint64_t seed = 1; seed <= 100; ++seed) {
        for (uint64_t interval = 1; interval <= 100; ++interval) {
            fullmag::fem::Context ctx;
            configure_thermal_context(ctx);
            ctx.thermal_brown.seed = seed;
            ctx.state.step_count = interval;
            fullmag::fem::refresh_thermal_brown_field(ctx);
            draws.push_back(ctx.thermal_brown.xi_xyz);
        }
    }
    std::sort(draws.begin(), draws.end());
    check(std::adjacent_find(draws.begin(), draws.end()) == draws.end(),
          "seed and interval pairs must not repeat raw draws in the 100x100 grid");

    fullmag::fem::Context first, replay;
    configure_thermal_context(first);
    configure_thermal_context(replay);
    first.thermal_brown.seed = replay.thermal_brown.seed = 17;
    first.state.step_count = replay.state.step_count = 23;
    fullmag::fem::refresh_thermal_brown_field(first);
    fullmag::fem::refresh_thermal_brown_field(replay);
    check(first.thermal_brown.xi_xyz == replay.thermal_brown.xi_xyz,
          "identical seed and interval must replay");
}

void seeded_streams_have_low_cross_correlation_and_continue() {
    fullmag::fem::Context a, b;
    configure_thermal_context(a);
    configure_thermal_context(b);
    a.thermal_brown.seed = 13;
    b.thermal_brown.seed = 29;
    double aa = 0.0, bb = 0.0, ab = 0.0;
    for (uint64_t interval = 0; interval < 4096; ++interval) {
        a.state.step_count = b.state.step_count = interval;
        fullmag::fem::refresh_thermal_brown_field(a);
        fullmag::fem::refresh_thermal_brown_field(b);
        const double x = a.thermal_brown.xi_xyz[0];
        const double y = b.thermal_brown.xi_xyz[0];
        aa += x * x;
        bb += y * y;
        ab += x * y;
    }
    check(std::abs(ab / std::sqrt(aa * bb)) < 0.08, "distinct seeds have low raw-draw correlation");

    fullmag::fem::Context continued, whole;
    configure_thermal_context(continued);
    configure_thermal_context(whole);
    continued.thermal_brown.interval_offset = 100;
    continued.state.step_count = 3;
    whole.state.step_count = 103;
    fullmag::fem::refresh_thermal_brown_field(continued);
    fullmag::fem::refresh_thermal_brown_field(whole);
    check(continued.thermal_brown.xi_xyz == whole.thermal_brown.xi_xyz,
          "continued stage uses the next global thermal interval");
}

void retry_reuses_raw_normal_and_rescales_thermal_field() {
    fullmag::fem::Context ctx;
    configure_thermal_context(ctx);

    fullmag::fem::refresh_thermal_brown_field(ctx);
    const auto first_refresh = ctx.thermal_brown.h_xyz;
    const auto first_raw_draw = ctx.thermal_brown.xi_xyz;
    const double first_sigma = ctx.thermal_brown.sigma;

    ctx.adaptive_dt.current_dt *= 0.25;
    fullmag::fem::refresh_thermal_brown_field(ctx);

    const double retry_sigma = ctx.thermal_brown.sigma;
    const double scale = retry_sigma / first_sigma;
    check(scale > 0.0, "retry Brown scale must be positive");
    check(
        ctx.thermal_brown.xi_xyz == first_raw_draw,
        "retry must reuse the same raw Brown unit-normal draw");
    for (size_t component = 0; component < 3u; ++component) {
        check_near(
            ctx.thermal_brown.h_xyz[component],
            scale * first_refresh[component],
            1e-12 * retry_sigma,
            "retry Brown field must rescale only with retry dt");
    }
    check(
        retry_sigma != first_sigma,
        "retry dt must update the Brown sigma diagnostic");
    check_near(
        ctx.thermal_brown.last_refresh_dt,
        ctx.adaptive_dt.current_dt,
        0.0,
        "retry dt diagnostic");
}

std::vector<double> collect_thermal_samples(double dt, int sample_count) {
    fullmag::fem::Context ctx;
    configure_thermal_context(ctx);
    ctx.mesh.n_nodes = 1;
    ctx.mesh.node_volumes = {1.0e-27};
    ctx.mesh.magnetic_node_mask = {1u};
    ctx.material_fields.alpha_field = {0.1};
    ctx.material_fields.Ms_field = {800e3};
    ctx.adaptive_dt.current_dt = dt;
    ctx.thermal_brown.seed = 987654321ull;
    fullmag::fem::initialize_thermal_brown_field(ctx);

    std::vector<double> samples;
    samples.reserve(static_cast<size_t>(sample_count) * 3u);
    for (int sample = 0; sample < sample_count; ++sample) {
        ctx.state.current_time = static_cast<double>(sample + 1) * dt;
        ctx.state.step_count = sample + 1;
        fullmag::fem::refresh_thermal_brown_field(ctx);
        samples.push_back(ctx.thermal_brown.h_xyz[0]);
        samples.push_back(ctx.thermal_brown.h_xyz[1]);
        samples.push_back(ctx.thermal_brown.h_xyz[2]);
    }
    return samples;
}

double sample_variance(const std::vector<double> &samples) {
    check(samples.size() > 1u, "thermal variance requires at least two samples");
    double mean = 0.0;
    for (double sample : samples) {
        mean += sample;
    }
    mean /= static_cast<double>(samples.size());

    double sum_squared_deviation = 0.0;
    for (double sample : samples) {
        const double deviation = sample - mean;
        sum_squared_deviation += deviation * deviation;
    }
    return sum_squared_deviation / static_cast<double>(samples.size() - 1u);
}

void check_relative(double actual, double expected, double tolerance, const char *msg) {
    const double relative_error = std::fabs(actual - expected) / std::fabs(expected);
    if (relative_error > tolerance) {
        std::fprintf(
            stderr,
            "FAIL: %s: expected %.17g, got %.17g (relative error %.6g > %.6g)\n",
            msg,
            expected,
            actual,
            relative_error,
            tolerance);
        std::exit(1);
    }
}

void sampled_variance_scales_with_accepted_dt() {
    const double dt_short = 1.0e-12;
    const double dt_long = 4.0e-12;
    const int sample_count = 4096;

    const double sigma_short = fullmag::fem::thermal_brown_sigma(
        300.0,
        0.1,
        2.211e5,
        800e3,
        1.0e-27,
        dt_short);
    const double sigma_long = fullmag::fem::thermal_brown_sigma(
        300.0,
        0.1,
        2.211e5,
        800e3,
        1.0e-27,
        dt_long);

    const double variance_short = sample_variance(collect_thermal_samples(dt_short, sample_count));
    const double variance_long = sample_variance(collect_thermal_samples(dt_long, sample_count));

    check_relative(variance_short, sigma_short * sigma_short, 0.08, "short-dt Brown variance");
    check_relative(variance_long, sigma_long * sigma_long, 0.08, "long-dt Brown variance");
    check_relative(
        variance_short / variance_long,
        dt_long / dt_short,
        0.10,
        "Brown variance inverse-dt scaling");
}

void disabled_or_invalid_state_clears_thermal_field() {
    fullmag::fem::Context ctx;
    ctx.mesh.n_nodes = 1;
    ctx.thermal_brown.temperature = 0.0;
    ctx.adaptive_dt.current_dt = 1.0e-12;
    ctx.thermal_brown.h_xyz = {1.0, 2.0, 3.0};

    fullmag::fem::refresh_thermal_brown_field(ctx);

    check_near(ctx.thermal_brown.sigma, 0.0, 0.0, "disabled thermal sigma");
    check_near(ctx.thermal_brown.h_xyz[0], 0.0, 0.0, "disabled thermal Hx");
    check_near(ctx.thermal_brown.h_xyz[1], 0.0, 0.0, "disabled thermal Hy");
    check_near(ctx.thermal_brown.h_xyz[2], 0.0, 0.0, "disabled thermal Hz");
}

void thermal_field_adds_to_effective_field() {
    fullmag::fem::Context ctx;
    ctx.mesh.n_nodes = 1;
    ctx.thermal_brown.temperature = 300.0;
    ctx.thermal_brown.h_xyz = {1.0, 2.0, 3.0};

    std::vector<double> h_eff = {10.0, 20.0, 30.0};
    fullmag::fem::add_thermal_brown_field(ctx, h_eff);

    check_near(h_eff[0], 11.0, 0.0, "thermal Hx added");
    check_near(h_eff[1], 22.0, 0.0, "thermal Hy added");
    check_near(h_eff[2], 33.0, 0.0, "thermal Hz added");

    ctx.thermal_brown.temperature = 0.0;
    fullmag::fem::add_thermal_brown_field(ctx, h_eff);
    check_near(h_eff[0], 11.0, 0.0, "disabled thermal add skipped");
}

void thermal_plan_import_sets_temperature_seed_and_initializes_buffer() {
    fullmag::fem::Context ctx;
    ctx.mesh.n_nodes = 2;
    fullmag_fem_plan_desc plan{};
    plan.temperature = 300.0;
    plan.thermal_seed = 987654321ull;

    fullmag::fem::initialize_thermal_brown_plan_fields(ctx, plan);

    check_near(ctx.thermal_brown.temperature, 300.0, 0.0, "Brown temperature copied from plan");
    check(ctx.thermal_brown.seed == 987654321ull, "Brown thermal seed copied from plan");
    check(ctx.thermal_brown.h_xyz == std::vector<double>({0.0, 0.0, 0.0, 0.0, 0.0, 0.0}),
          "Brown plan import initializes thermal field buffer");
}

void setup_two_tet_dg0_context(
    fullmag::fem::Context &ctx,
    bool second_tet_magnetic,
    double ms_tet0,
    double ms_tet1)
{
    const double l = 1.0e-8;
    ctx.mesh.n_nodes = 5;
    ctx.mesh.n_elements = 2;
    ctx.mesh.nodes_xyz = {
        0.0, 0.0, 0.0,
        l, 0.0, 0.0,
        0.0, l, 0.0,
        0.0, 0.0, l,
        0.0, 0.0, -l,
    };
    ctx.mesh.cell_types = {FULLMAG_FEM_CELL_TET4, FULLMAG_FEM_CELL_TET4};
    ctx.mesh.cell_offsets = {0u, 4u, 8u};
    ctx.mesh.cell_nodes = {0u, 1u, 2u, 3u, 0u, 2u, 1u, 4u};
    ctx.mesh.magnetic_element_mask = {1u, static_cast<uint8_t>(second_tet_magnetic ? 1u : 0u)};
    ctx.mesh.magnetic_node_mask = {1u, 1u, 1u, 1u, static_cast<uint8_t>(second_tet_magnetic ? 1u : 0u)};

    ctx.material_fields.material.saturation_magnetisation = ms_tet0;
    ctx.material_fields.material.damping = 0.05;
    ctx.material_fields.material.gyromagnetic_ratio = 2.2127615e5;
    ctx.material_fields.material.exchange_stiffness = 1.3e-11;
    ctx.material_fields.Ms_element_field = {ms_tet0, ms_tet1};

    ctx.thermal_brown.temperature = 300.0;
    ctx.thermal_brown.seed = 20261206ull;
    ctx.adaptive_dt.current_dt = 5.0e-14;
    ctx.state.step_count = 3u;
    ctx.state.current_time = 1.5e-13;
}

double recover_node_sigma(const fullmag::fem::Context &ctx, size_t node) {
    for (size_t c = 0; c < 3u; ++c) {
        const double xi = ctx.thermal_brown.xi_xyz[node * 3u + c];
        if (std::fabs(xi) > 1.0e-6) {
            return ctx.thermal_brown.h_xyz[node * 3u + c] / xi;
        }
    }
    check(false, "expected non-zero unit-normal draw at active node");
    return 0.0;
}

void thermal_moments_are_reused_and_invalidated() {
    fullmag::fem::Context ctx;
    setup_two_tet_dg0_context(ctx, true, 7.0e5, 1.1e6);
    fullmag::fem::initialize_thermal_brown_field(ctx);
    fullmag::fem::refresh_thermal_brown_field(ctx);
    const auto first = ctx.thermal_brown.h_xyz;
    check(ctx.thermal_brown.moment_assembly_count == 1, "first thermal moment assembly");
    ++ctx.state.step_count;
    fullmag::fem::refresh_thermal_brown_field(ctx);
    check(ctx.thermal_brown.moment_assembly_count == 1, "unchanged material reuses thermal moments");
    ctx.material_fields.Ms_element_field[0] *= 2.0;
    fullmag::fem::invalidate_thermal_brown_moments(ctx);
    --ctx.state.step_count;
    fullmag::fem::refresh_thermal_brown_field(ctx);
    check(ctx.thermal_brown.moment_assembly_count == 2, "changed material reassembles moments");
    check(ctx.thermal_brown.h_xyz != first, "changed Ms changes field scale");
}

void dg0_thermal_uses_variational_ms_weighted_nodal_mass_without_nonmagnetic_dilution() {
    const double l = 1.0e-8;
    const double tet_vol = (l * l * l) / 6.0;
    const double node_vol = tet_vol * 0.25;

    // Case A: 1 magnetic tet + 1 adjacent nonmagnetic tet (e.g. air/insulator sharing face 0-1-2).
    {
        fullmag::fem::Context ctx;
        setup_two_tet_dg0_context(ctx, false, 800.0e3, 400.0e3);
        fullmag::fem::initialize_thermal_brown_field(ctx);
        fullmag::fem::refresh_thermal_brown_field(ctx);

        const double expected_w = 800.0e3 * node_vol;
        const double expected_sigma = fullmag::fem::thermal_brown_sigma(
            ctx.thermal_brown.temperature,
            ctx.material_fields.material.damping,
            ctx.material_fields.material.gyromagnetic_ratio,
            1.0,
            expected_w,
            ctx.adaptive_dt.current_dt);

        check_relative(recover_node_sigma(ctx, 0u), expected_sigma, 1.0e-12,
                       "shared interface node ignores adjacent nonmagnetic tet");
        check_relative(recover_node_sigma(ctx, 3u), expected_sigma, 1.0e-12,
                       "interior magnetic node matches exact W_i");
        check_near(ctx.thermal_brown.h_xyz[12], 0.0, 0.0, "nonmagnetic vertex Hx zeroed");
        check_near(ctx.thermal_brown.h_xyz[13], 0.0, 0.0, "nonmagnetic vertex Hy zeroed");
        check_near(ctx.thermal_brown.h_xyz[14], 0.0, 0.0, "nonmagnetic vertex Hz zeroed");
    }

    // Case B: 2 adjacent magnetic tets with distinct Ms share interface nodes (0, 1, 2).
    {
        fullmag::fem::Context ctx;
        setup_two_tet_dg0_context(ctx, true, 800.0e3, 1200.0e3);
        fullmag::fem::initialize_thermal_brown_field(ctx);
        fullmag::fem::refresh_thermal_brown_field(ctx);

        const double w_shared = (800.0e3 + 1200.0e3) * node_vol;
        const double w_node3 = 800.0e3 * node_vol;
        const double w_node4 = 1200.0e3 * node_vol;
        const double sigma_shared = fullmag::fem::thermal_brown_sigma(
            ctx.thermal_brown.temperature,
            ctx.material_fields.material.damping,
            ctx.material_fields.material.gyromagnetic_ratio,
            1.0,
            w_shared,
            ctx.adaptive_dt.current_dt);
        const double sigma_node3 = fullmag::fem::thermal_brown_sigma(
            ctx.thermal_brown.temperature,
            ctx.material_fields.material.damping,
            ctx.material_fields.material.gyromagnetic_ratio,
            1.0,
            w_node3,
            ctx.adaptive_dt.current_dt);
        const double sigma_node4 = fullmag::fem::thermal_brown_sigma(
            ctx.thermal_brown.temperature,
            ctx.material_fields.material.damping,
            ctx.material_fields.material.gyromagnetic_ratio,
            1.0,
            w_node4,
            ctx.adaptive_dt.current_dt);

        check_relative(recover_node_sigma(ctx, 0u), sigma_shared, 1.0e-12,
                       "interface node sums Ms_e * V_e across both magnetic elements");
        check_relative(recover_node_sigma(ctx, 3u), sigma_node3, 1.0e-12,
                       "first region corner uses region-1 Ms");
        check_relative(recover_node_sigma(ctx, 4u), sigma_node4, 1.0e-12,
                       "second region corner uses region-2 Ms");
    }
}

#if FULLMAG_HAS_CUDA_RUNTIME
void gpu_thermal_kernel_matches_brown_variance_replay_mask_and_dg0_moment() {
    int device_count = 0;
    if (cudaGetDeviceCount(&device_count) != cudaSuccess || device_count == 0) {
        return;
    }

    constexpr int kN = 8192;
    const double ms_val = 800.0e3;
    const double alpha_val = 0.04;
    const double vol_val = 2.0e-25;
    const double gamma_red = 2.2127615e5;
    const double temperature = 300.0;
    const double dt = 5.0e-14;
    const uint64_t seed = 0x51a7e123456789abull;

    std::vector<double> h_ms(kN, ms_val);
    std::vector<double> h_alpha(kN, alpha_val);
    std::vector<double> h_vol(kN, vol_val);
    std::vector<double> h_w_ms(kN, 2.0 * ms_val * vol_val);
    std::vector<uint8_t> h_mask(kN, 1u);
    h_mask[0] = 0u;
    h_mask[kN - 1] = 0u;

    double *d_ms = nullptr, *d_alpha = nullptr, *d_vol = nullptr, *d_w_ms = nullptr;
    double *d_hx = nullptr, *d_hy = nullptr, *d_hz = nullptr;
    uint8_t *d_mask = nullptr;
    auto check_cuda = [](cudaError_t rc, const char *msg) {
        if (rc != cudaSuccess) {
            std::fprintf(stderr, "FAIL: %s: %s\n", msg, cudaGetErrorString(rc));
            std::exit(1);
        }
    };
    check_cuda(cudaMalloc(&d_ms, kN * sizeof(double)), "malloc d_ms");
    check_cuda(cudaMalloc(&d_alpha, kN * sizeof(double)), "malloc d_alpha");
    check_cuda(cudaMalloc(&d_vol, kN * sizeof(double)), "malloc d_vol");
    check_cuda(cudaMalloc(&d_w_ms, kN * sizeof(double)), "malloc d_w_ms");
    check_cuda(cudaMalloc(&d_hx, kN * sizeof(double)), "malloc d_hx");
    check_cuda(cudaMalloc(&d_hy, kN * sizeof(double)), "malloc d_hy");
    check_cuda(cudaMalloc(&d_hz, kN * sizeof(double)), "malloc d_hz");
    check_cuda(cudaMalloc(&d_mask, kN * sizeof(uint8_t)), "malloc d_mask");

    check_cuda(cudaMemcpy(d_ms, h_ms.data(), kN * sizeof(double), cudaMemcpyHostToDevice), "cpy ms");
    check_cuda(cudaMemcpy(d_alpha, h_alpha.data(), kN * sizeof(double), cudaMemcpyHostToDevice), "cpy alpha");
    check_cuda(cudaMemcpy(d_vol, h_vol.data(), kN * sizeof(double), cudaMemcpyHostToDevice), "cpy vol");
    check_cuda(cudaMemcpy(d_w_ms, h_w_ms.data(), kN * sizeof(double), cudaMemcpyHostToDevice), "cpy w_ms");
    check_cuda(cudaMemcpy(d_mask, h_mask.data(), kN * sizeof(uint8_t), cudaMemcpyHostToDevice), "cpy mask");

    fullmag::fem::fullmag_cuda_thermal_field_blocks(
        d_ms, d_alpha, d_vol, d_mask, d_hx, d_hy, d_hz, nullptr,
        gamma_red, alpha_val, temperature, dt, seed, 11ull, true, kN, nullptr, nullptr);
    check_cuda(cudaDeviceSynchronize(), "sync step 11");
    std::vector<double> hx1(kN), hy1(kN), hz1(kN);
    check_cuda(cudaMemcpy(hx1.data(), d_hx, kN * sizeof(double), cudaMemcpyDeviceToHost), "dl hx1");
    check_cuda(cudaMemcpy(hy1.data(), d_hy, kN * sizeof(double), cudaMemcpyDeviceToHost), "dl hy1");
    check_cuda(cudaMemcpy(hz1.data(), d_hz, kN * sizeof(double), cudaMemcpyDeviceToHost), "dl hz1");

    // Nonmagnetic boundary nodes stay zeroed.
    check_near(hx1[0], 0.0, 0.0, "gpu nonmagnetic node 0 Hx");
    check_near(hy1[0], 0.0, 0.0, "gpu nonmagnetic node 0 Hy");
    check_near(hz1[0], 0.0, 0.0, "gpu nonmagnetic node 0 Hz");
    check_near(hx1[kN - 1], 0.0, 0.0, "gpu nonmagnetic last node Hx");

    // Empirical mean & variance over 3 * (kN - 2) samples.
    std::vector<double> samples;
    samples.reserve(static_cast<size_t>(kN - 2) * 3u);
    for (int i = 1; i < kN - 1; ++i) {
        samples.push_back(hx1[i]);
        samples.push_back(hy1[i]);
        samples.push_back(hz1[i]);
    }
    const double expected_sigma = fullmag::fem::thermal_brown_sigma(
        temperature, alpha_val, gamma_red, ms_val, vol_val, dt);
    const double emp_var = sample_variance(samples);
    check_relative(emp_var, expected_sigma * expected_sigma, 0.05, "gpu thermal variance matches Brown FDT");

    // Replay bitwise identical for same seed and step_index.
    fullmag::fem::fullmag_cuda_thermal_field_blocks(
        d_ms, d_alpha, d_vol, d_mask, d_hx, d_hy, d_hz, nullptr,
        gamma_red, alpha_val, temperature, dt, seed, 11ull, true, kN, nullptr, nullptr);
    check_cuda(cudaDeviceSynchronize(), "sync replay");
    std::vector<double> hx_replay(kN);
    check_cuda(cudaMemcpy(hx_replay.data(), d_hx, kN * sizeof(double), cudaMemcpyDeviceToHost), "dl replay");
    check(hx_replay == hx1, "gpu thermal kernel replay is bitwise identical");

    // Variational W_i override scales field by 1/sqrt(W_new / W_old).
    fullmag::fem::fullmag_cuda_thermal_field_blocks(
        d_ms, d_alpha, d_vol, d_mask, d_hx, d_hy, d_hz, nullptr,
        gamma_red, alpha_val, temperature, dt, seed, 11ull, true, kN, nullptr, d_w_ms);
    check_cuda(cudaDeviceSynchronize(), "sync dg0 override");
    std::vector<double> hx_dg0(kN);
    check_cuda(cudaMemcpy(hx_dg0.data(), d_hx, kN * sizeof(double), cudaMemcpyDeviceToHost), "dl dg0");
    const double inv_sqrt2 = 1.0 / std::sqrt(2.0);
    for (int i = 1; i < kN - 1; ++i) {
        check_near(hx_dg0[i], hx1[i] * inv_sqrt2, 1.0e-12 * expected_sigma,
                   "gpu variational W_i scales H_therm by 1/sqrt(2)");
    }

    // Distinct step_index draws a fresh field.
    fullmag::fem::fullmag_cuda_thermal_field_blocks(
        d_ms, d_alpha, d_vol, d_mask, d_hx, d_hy, d_hz, nullptr,
        gamma_red, alpha_val, temperature, dt, seed, 12ull, true, kN, nullptr, nullptr);
    check_cuda(cudaDeviceSynchronize(), "sync step 12");
    std::vector<double> hx_next(kN);
    check_cuda(cudaMemcpy(hx_next.data(), d_hx, kN * sizeof(double), cudaMemcpyDeviceToHost), "dl next");
    check(hx_next != hx1, "gpu thermal kernel step advance produces distinct field");

    cudaFree(d_ms);
    cudaFree(d_alpha);
    cudaFree(d_vol);
    cudaFree(d_w_ms);
    cudaFree(d_hx);
    cudaFree(d_hy);
    cudaFree(d_hz);
    cudaFree(d_mask);
}
#endif

} // namespace

int main() {
    thermal_brown_responsibilities_are_owned_by_separate_modules();
    thermal_brown_source_files_document_module_boundaries();
    thermal_brown_gamma_convention_is_documented();
    thermal_brown_runtime_state_is_owned_by_sampler_module();
    sigma_formula_matches_brown_field_contract();
    refresh_uses_per_node_sigma_mask_and_cache();
    seeded_replay_is_deterministic_for_same_time_and_dt();
    seeded_stream_separates_seed_and_interval_roles();
    seeded_streams_have_low_cross_correlation_and_continue();
    retry_reuses_raw_normal_and_rescales_thermal_field();
    sampled_variance_scales_with_accepted_dt();
    disabled_or_invalid_state_clears_thermal_field();
    thermal_field_adds_to_effective_field();
    thermal_plan_import_sets_temperature_seed_and_initializes_buffer();
    thermal_moments_are_reused_and_invalidated();
    dg0_thermal_uses_variational_ms_weighted_nodal_mass_without_nonmagnetic_dilution();
#if FULLMAG_HAS_CUDA_RUNTIME
    gpu_thermal_kernel_matches_brown_variance_replay_mask_and_dg0_moment();
#endif
    return 0;
}
