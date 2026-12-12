#include "cpu/frequency_domain/nonlinear/waveguide_orbit_field.hpp"

#include <algorithm>
#include <array>
#include <cmath>
#include <complex>
#include <cstdio>
#include <cstdlib>
#include <limits>
#include <string>
#include <vector>

namespace {

using Complex = std::complex<double>;

constexpr double kMu0 = 1.2566370614359173e-6;
constexpr double kTwoPi = 6.283185307179586476925286766559;
constexpr double kMs = 8.0e5;
constexpr double kGamma0 = 2.211e5;
constexpr double kLength = 1.0e-9;
constexpr std::size_t kNodeCount = 9u;
constexpr std::size_t kTriangleCount = 12u;
constexpr std::size_t kMagneticNodeCount = 5u;
constexpr std::size_t kDirichletPotentialNodeCount = 4u;
constexpr std::size_t kFreePotentialCount =
    kNodeCount - kDirichletPotentialNodeCount;
constexpr std::size_t kPhaseCount = 17u;

// The inner square is a four-triangle magnetic core. Eight air triangles
// surround it. The four outer-square edges are explicitly Dirichlet, leaving
// the four inner vertices and center as free P1 potential unknowns.
constexpr std::array<double, 2u * kNodeCount> kNodesUvM{
    -2.0 * kLength, -2.0 * kLength,
     2.0 * kLength, -2.0 * kLength,
     2.0 * kLength,  2.0 * kLength,
    -2.0 * kLength,  2.0 * kLength,
    -1.0 * kLength, -1.0 * kLength,
     1.0 * kLength, -1.0 * kLength,
     1.0 * kLength,  1.0 * kLength,
    -1.0 * kLength,  1.0 * kLength,
     0.0, 0.0,
};

constexpr std::array<std::uint32_t, 3u * kTriangleCount> kTriangles{
    // Magnetic inner square.
    8u, 4u, 5u,  8u, 5u, 6u,  8u, 6u, 7u,  8u, 7u, 4u,
    // Finite air ring: bottom, right, top, and left sides.
    0u, 1u, 5u,  0u, 5u, 4u,
    1u, 2u, 6u,  1u, 6u, 5u,
    2u, 3u, 7u,  2u, 7u, 6u,
    3u, 0u, 4u,  3u, 4u, 7u,
};

constexpr std::array<std::uint8_t, kTriangleCount> kMagneticMask{
    1u, 1u, 1u, 1u, 0u, 0u, 0u, 0u, 0u, 0u, 0u, 0u,
};

constexpr std::array<std::uint32_t, 8u> kOuterDirichletEdges{
    0u, 1u, 1u, 2u, 2u, 3u, 3u, 0u,
};

constexpr std::array<double, kTriangleCount> kMsByElement{
    kMs, kMs, kMs, kMs, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0,
};

constexpr std::array<double, kTriangleCount> kExchangeByElement{};

struct TriangleGeometry {
    std::array<std::uint32_t, 3> nodes{};
    double area_m2 = 0.0;
    std::array<std::array<double, 2>, 3> grad_per_m{};
};

void require(bool condition, const char *reason)
{
    if (!condition) {
        std::fprintf(stderr, "waveguide_orbit_field_contract: %s\n", reason);
        std::abort();
    }
}

double p1_mass_entry(double area, std::size_t row, std::size_t column)
{
    return area * (row == column ? 1.0 / 6.0 : 1.0 / 12.0);
}

std::array<TriangleGeometry, kTriangleCount> triangle_geometry()
{
    std::array<TriangleGeometry, kTriangleCount> result{};
    for (std::size_t element = 0u; element < kTriangleCount; ++element) {
        TriangleGeometry &triangle = result[element];
        for (std::size_t local = 0u; local < 3u; ++local) {
            triangle.nodes[local] = kTriangles[3u * element + local];
        }
        const std::uint32_t n0 = triangle.nodes[0];
        const std::uint32_t n1 = triangle.nodes[1];
        const std::uint32_t n2 = triangle.nodes[2];
        const double x0 = kNodesUvM[2u * n0];
        const double y0 = kNodesUvM[2u * n0 + 1u];
        const double x1 = kNodesUvM[2u * n1];
        const double y1 = kNodesUvM[2u * n1 + 1u];
        const double x2 = kNodesUvM[2u * n2];
        const double y2 = kNodesUvM[2u * n2 + 1u];
        const double det = (x1 - x0) * (y2 - y0) - (x2 - x0) * (y1 - y0);
        triangle.area_m2 = 0.5 * std::abs(det);
        triangle.grad_per_m = {{
            {{(y1 - y2) / det, (x2 - x1) / det}},
            {{(y2 - y0) / det, (x0 - x2) / det}},
            {{(y0 - y1) / det, (x1 - x0) / det}},
        }};
    }
    return result;
}

std::vector<double> solve_dense_real(
    std::vector<double> matrix,
    std::vector<double> rhs,
    std::size_t size)
{
    require(matrix.size() == size * size && rhs.size() == size,
            "independent dense oracle received an invalid shape");
    require(size > 0u,
            "independent dense oracle cannot solve an empty system");
    double matrix_scale = 0.0;
    for (double value : matrix) {
        require(std::isfinite(value),
                "independent dense oracle received a non-finite matrix");
        matrix_scale = std::max(matrix_scale, std::abs(value));
    }
    require(matrix_scale > 0.0,
            "independent dense oracle received a zero matrix");
    const double pivot_tolerance =
        std::numeric_limits<double>::epsilon() *
        static_cast<double>(size) * matrix_scale;
    for (std::size_t column = 0u; column < size; ++column) {
        std::size_t pivot = column;
        for (std::size_t row = column + 1u; row < size; ++row) {
            if (std::abs(matrix[row * size + column]) >
                std::abs(matrix[pivot * size + column])) {
                pivot = row;
            }
        }
        require(std::isfinite(matrix[pivot * size + column]) &&
                    std::abs(matrix[pivot * size + column]) > pivot_tolerance,
                "independent dense oracle found a singular Dirichlet system");
        if (pivot != column) {
            for (std::size_t j = column; j < size; ++j) {
                std::swap(matrix[column * size + j], matrix[pivot * size + j]);
            }
            std::swap(rhs[column], rhs[pivot]);
        }
        const double diagonal = matrix[column * size + column];
        for (std::size_t row = column + 1u; row < size; ++row) {
            const double factor = matrix[row * size + column] / diagonal;
            matrix[row * size + column] = 0.0;
            for (std::size_t j = column + 1u; j < size; ++j) {
                matrix[row * size + j] -= factor * matrix[column * size + j];
            }
            rhs[row] -= factor * rhs[column];
        }
    }

    std::vector<double> solution(size, 0.0);
    for (std::size_t reverse = 0u; reverse < size; ++reverse) {
        const std::size_t row = size - 1u - reverse;
        double value = rhs[row];
        for (std::size_t column = row + 1u; column < size; ++column) {
            value -= matrix[row * size + column] * solution[column];
        }
        solution[row] = value / matrix[row * size + row];
    }
    return solution;
}

std::vector<Complex> solve_dense_complex(
    const std::vector<double> &matrix,
    const std::vector<Complex> &rhs,
    std::size_t size)
{
    std::vector<double> real_rhs(size);
    std::vector<double> imaginary_rhs(size);
    for (std::size_t row = 0u; row < size; ++row) {
        real_rhs[row] = rhs[row].real();
        imaginary_rhs[row] = rhs[row].imag();
    }
    const auto real_solution = solve_dense_real(matrix, real_rhs, size);
    const auto imaginary_solution = solve_dense_real(matrix, imaginary_rhs, size);
    std::vector<Complex> solution(size);
    for (std::size_t row = 0u; row < size; ++row) {
        solution[row] = Complex(real_solution[row], imaginary_solution[row]);
    }
    return solution;
}

std::vector<Complex> independent_finite_air_p1_field_mode(
    double signed_k_rad_per_m,
    const std::array<Complex, 3u * kNodeCount> &magnetization_mode)
{
    const auto elements = triangle_geometry();
    constexpr std::array<int, kNodeCount> potential_dof{
        -1, -1, -1, -1, 0, 1, 2, 3, 4,
    };
    constexpr std::array<int, kNodeCount> magnetic_spin{
        -1, -1, -1, -1, 0, 1, 2, 3, 4,
    };

    const double hk = signed_k_rad_per_m;
    const double hk_squared = hk * hk;
    std::vector<double> potential_matrix(kFreePotentialCount * kFreePotentialCount, 0.0);
    std::vector<Complex> potential_rhs(kFreePotentialCount, Complex{});

    for (std::size_t element = 0u; element < kTriangleCount; ++element) {
        const TriangleGeometry &triangle = elements[element];
        for (std::size_t row = 0u; row < 3u; ++row) {
            const int row_dof = potential_dof[triangle.nodes[row]];
            if (row_dof < 0) {
                continue;
            }
            for (std::size_t column = 0u; column < 3u; ++column) {
                const int column_dof = potential_dof[triangle.nodes[column]];
                if (column_dof < 0) {
                    continue;
                }
                const double stiffness = triangle.area_m2 *
                    (triangle.grad_per_m[row][0] * triangle.grad_per_m[column][0] +
                     triangle.grad_per_m[row][1] * triangle.grad_per_m[column][1]);
                potential_matrix[static_cast<std::size_t>(row_dof) * kFreePotentialCount +
                                 static_cast<std::size_t>(column_dof)] +=
                    stiffness + hk_squared * p1_mass_entry(
                        triangle.area_m2, row, column);
            }
        }

        if (kMagneticMask[element] == 0u) {
            continue;
        }
        Complex sum_m_u{};
        Complex sum_m_v{};
        for (std::size_t local = 0u; local < 3u; ++local) {
            const std::size_t node = triangle.nodes[local];
            sum_m_u += magnetization_mode[3u * node];
            sum_m_v += magnetization_mode[3u * node + 1u];
        }
        for (std::size_t row = 0u; row < 3u; ++row) {
            const int row_dof = potential_dof[triangle.nodes[row]];
            if (row_dof < 0) {
                continue;
            }
            Complex axial_integral{};
            for (std::size_t column = 0u; column < 3u; ++column) {
                axial_integral += p1_mass_entry(triangle.area_m2, row, column) *
                    magnetization_mode[3u * triangle.nodes[column] + 2u];
            }
            const Complex transverse_integral =
                kMs * triangle.area_m2 / 3.0 *
                (triangle.grad_per_m[row][0] * sum_m_u +
                 triangle.grad_per_m[row][1] * sum_m_v);
            potential_rhs[static_cast<std::size_t>(row_dof)] +=
                transverse_integral + Complex(0.0, hk * kMs) * axial_integral;
        }
    }

    const std::vector<Complex> potential_free = solve_dense_complex(
        potential_matrix, potential_rhs, kFreePotentialCount);
    std::array<Complex, kNodeCount> potential_node{};
    for (std::size_t node = 0u; node < kNodeCount; ++node) {
        const int dof = potential_dof[node];
        if (dof >= 0) {
            potential_node[node] = potential_free[static_cast<std::size_t>(dof)];
        }
    }

    std::vector<double> magnetic_mass(
        kMagneticNodeCount * kMagneticNodeCount, 0.0);
    std::array<Complex, 3u * kMagneticNodeCount> weak_field{};
    for (std::size_t element = 0u; element < kTriangleCount; ++element) {
        if (kMagneticMask[element] == 0u) {
            continue;
        }
        const TriangleGeometry &triangle = elements[element];
        std::array<Complex, 2> potential_gradient{};
        for (std::size_t local = 0u; local < 3u; ++local) {
            potential_gradient[0] += triangle.grad_per_m[local][0] *
                potential_node[triangle.nodes[local]];
            potential_gradient[1] += triangle.grad_per_m[local][1] *
                potential_node[triangle.nodes[local]];
        }
        for (std::size_t row = 0u; row < 3u; ++row) {
            const std::size_t row_spin = static_cast<std::size_t>(
                magnetic_spin[triangle.nodes[row]]);
            weak_field[3u * row_spin] +=
                -kMs * triangle.area_m2 / 3.0 * potential_gradient[0];
            weak_field[3u * row_spin + 1u] +=
                -kMs * triangle.area_m2 / 3.0 * potential_gradient[1];
            Complex axial_integral{};
            for (std::size_t column = 0u; column < 3u; ++column) {
                const std::size_t column_spin = static_cast<std::size_t>(
                    magnetic_spin[triangle.nodes[column]]);
                const double mass = p1_mass_entry(triangle.area_m2, row, column);
                magnetic_mass[row_spin * kMagneticNodeCount + column_spin] +=
                    kMs * mass;
                axial_integral += mass * potential_node[triangle.nodes[column]];
            }
            weak_field[3u * row_spin + 2u] +=
                Complex(0.0, hk * kMs) * axial_integral;
        }
    }

    std::vector<double> mass_matrix = std::move(magnetic_mass);
    std::vector<Complex> field_mode(3u * kMagneticNodeCount);
    for (std::size_t component = 0u; component < 3u; ++component) {
        std::vector<Complex> rhs(kMagneticNodeCount);
        for (std::size_t spin = 0u; spin < kMagneticNodeCount; ++spin) {
            rhs[spin] = weak_field[3u * spin + component];
        }
        const auto solution = solve_dense_complex(
            mass_matrix, rhs, kMagneticNodeCount);
        for (std::size_t spin = 0u; spin < kMagneticNodeCount; ++spin) {
            field_mode[3u * spin + component] = solution[spin];
        }
    }
    return field_mode;
}

fullmag::fem::nonlinear::WaveguideOrbitFieldProblem make_problem(
    double signed_k_rad_per_m)
{
    fullmag::fem::nonlinear::WaveguideOrbitFieldProblem problem{};
    problem.node_count = kNodeCount;
    problem.triangle_count = kTriangleCount;
    problem.outer_dirichlet_edge_count = kOuterDirichletEdges.size() / 2u;
    problem.nodes_uv_m = kNodesUvM.data();
    problem.triangle_nodes = kTriangles.data();
    problem.magnetic_element_mask = kMagneticMask.data();
    problem.outer_dirichlet_edges = kOuterDirichletEdges.data();
    problem.saturation_magnetization_a_per_m_by_element = kMsByElement.data();
    problem.exchange_a_j_per_m_by_element = kExchangeByElement.data();
    problem.gamma0_m_per_a_s = kGamma0;
    problem.wave_number_rad_per_m = signed_k_rad_per_m;
    problem.frame_e_u_xyz = {1.0, 0.0, 0.0};
    problem.frame_e_v_xyz = {0.0, 1.0, 0.0};
    problem.frame_axis_xyz = {0.0, 0.0, 1.0};
    problem.demag_enabled = true;
    return problem;
}

struct OrbitBatch {
    std::vector<double> phase_rad;
    std::vector<double> magnetization_aos;
    std::vector<double> field_aos;
    std::array<Complex, 3u * kNodeCount> magnetization_mode{};
};

OrbitBatch evaluate_with_provider(double signed_k_rad_per_m, bool axial_magnetization)
{
    using fullmag::fem::nonlinear::WaveguideOrbitField;

    WaveguideOrbitField field(make_problem(signed_k_rad_per_m));
    std::string error;
    const bool prepared = field.prepare(error);
    require(prepared, error.c_str());
    require(field.magnetic_nodes() ==
                std::vector<std::uint32_t>({4u, 5u, 6u, 7u, 8u}),
            "operator active magnetic node ordering is not the expected P1 order");
    require(field.spin_action_per_length_j_s_per_m().size() == kMagneticNodeCount,
            "operator did not expose one per-length spin action weight per magnetic node");
    for (double weight : field.spin_action_per_length_j_s_per_m()) {
        require(std::isfinite(weight) && weight > 0.0,
                "magnetic-node action weights must be positive and finite");
    }

    OrbitBatch batch{};
    batch.phase_rad.resize(kPhaseCount);
    batch.magnetization_aos.resize(kPhaseCount * kMagneticNodeCount * 3u);
    batch.field_aos.assign(batch.magnetization_aos.size(), 0.0);

    // m is a deliberately non-unit, full ambient vector, not a tangent pair.
    // The local (u,v,z) frame is identity, so each active node receives the
    // same physical vector while all three components participate in demag.
    batch.magnetization_mode[0] = Complex(0.31 / 2.0, 0.0);
    batch.magnetization_mode[1] = Complex(0.0, -0.17 / 2.0);
    batch.magnetization_mode[2] = axial_magnetization
        ? Complex(0.23 / 2.0, -0.11 / 2.0)
        : Complex{};
    for (std::size_t node = 1u; node < kNodeCount; ++node) {
        for (std::size_t component = 0u; component < 3u; ++component) {
            batch.magnetization_mode[3u * node + component] =
                batch.magnetization_mode[component];
        }
    }

    constexpr double phase_offset = 0.37;
    for (std::size_t phase = 0u; phase < kPhaseCount; ++phase) {
        const double tau = kTwoPi *
            (static_cast<double>(phase) + phase_offset) /
            static_cast<double>(kPhaseCount);
        batch.phase_rad[phase] = tau;
        const std::array<double, 3> m{
            0.31 * std::cos(tau),
            0.17 * std::sin(tau),
            axial_magnetization
                ? 0.23 * std::cos(tau) + 0.11 * std::sin(tau)
                : 0.0,
        };
        const double norm = std::hypot(std::hypot(m[0], m[1]), m[2]);
        require(norm < 1.0 && std::abs(norm - 1.0) > 0.1,
                "fixture must exercise full m without unit-sphere projection");
        for (std::size_t spin = 0u; spin < kMagneticNodeCount; ++spin) {
            for (std::size_t component = 0u; component < 3u; ++component) {
                batch.magnetization_aos[
                    3u * (phase * kMagneticNodeCount + spin) + component] = m[component];
            }
        }
    }

    const auto callback = field.callback();
    std::array<char, 512> callback_error{};
    require(callback.evaluate_batch(
                callback.user_context,
                kPhaseCount,
                kMagneticNodeCount,
                batch.phase_rad.data(),
                batch.magnetization_aos.data(),
                batch.field_aos.data(),
                callback_error.data(),
                callback_error.size()),
            callback_error.data());
    return batch;
}

void compare_with_independent_finite_air_oracle(
    const OrbitBatch &batch,
    double signed_k_rad_per_m)
{
    const auto mode_field = independent_finite_air_p1_field_mode(
        signed_k_rad_per_m, batch.magnetization_mode);
    for (std::size_t phase = 0u; phase < kPhaseCount; ++phase) {
        const double tau = batch.phase_rad[phase];
        const Complex phase_factor(std::cos(tau), std::sin(tau));
        for (std::size_t spin = 0u; spin < kMagneticNodeCount; ++spin) {
            for (std::size_t component = 0u; component < 3u; ++component) {
                const double expected = 2.0 *
                    (mode_field[3u * spin + component] * phase_factor).real();
                const double actual = batch.field_aos[
                    3u * (phase * kMagneticNodeCount + spin) + component];
                const double scale = std::max({
                    1.0, std::abs(expected), std::abs(actual)});
                require(std::abs(actual - expected) <= 3.0e-8 * scale,
                        "sparse FEM field differs from independent finite-air P1 assembly");
            }
        }
    }
}

double maximum_absolute_component(const OrbitBatch &batch, std::size_t component)
{
    double maximum = 0.0;
    for (std::size_t phase = 0u; phase < kPhaseCount; ++phase) {
        for (std::size_t spin = 0u; spin < kMagneticNodeCount; ++spin) {
            maximum = std::max(maximum, std::abs(batch.field_aos[
                3u * (phase * kMagneticNodeCount + spin) + component]));
        }
    }
    return maximum;
}

void nyquist_retains_the_even_axial_demagnetizing_field()
{
    using fullmag::fem::nonlinear::WaveguideOrbitField;
    constexpr std::size_t count = 16;
    constexpr std::size_t columns = 3u * kMagneticNodeCount;
    for (double k : {-0.63e9, 0.63e9}) {
        WaveguideOrbitField field(make_problem(k));
        std::string error;
        const bool prepared = field.prepare(error);
        require(prepared, error.c_str());
        std::array<double, count> phases{};
        std::array<double, count * columns> m{}, result{};
        std::array<Complex, 3u * kNodeCount> mode{};
        for (auto node : field.magnetic_nodes()) {
            mode[3u * node + 2u] = 1.0;
        }
        // The real grid aliases +M/2 and -M/2. Their equal-amplitude
        // superposition keeps the longitudinal k^2 term and cancels odd terms.
        const auto plus = independent_finite_air_p1_field_mode(k * (count / 2), mode);
        const auto minus = independent_finite_air_p1_field_mode(-k * (count / 2), mode);
        require(plus.back().real() < -1e5,
                "fixture must have a resolved longitudinal Nyquist field");
        for (double offset : {0.0, 0.37}) {
            for (std::size_t p = 0; p < count; ++p) {
                phases[p] = kTwoPi * (p + offset) / count;
                for (std::size_t spin = 0; spin < kMagneticNodeCount; ++spin) {
                    m[p * columns + 3u * spin + 2u] = p % 2 == 0 ? 1.0 : -1.0;
                }
            }
            std::array<char, 512> message{};
            require(field.evaluate_batch(count, kMagneticNodeCount, phases.data(),
                        m.data(), result.data(), message.data(), message.size()), message.data());
            for (std::size_t p = 0; p < count; ++p) {
                const double sign = p % 2 == 0 ? 1.0 : -1.0;
                for (std::size_t i = 0; i < columns; ++i) {
                    const double expected = sign * 0.5 * (plus[i] + minus[i]).real();
                    require(std::abs(result[p * columns + i] - expected) <=
                                3.0e-8 * std::max(1.0, std::abs(expected)),
                            "even-grid Nyquist demag must average the two signed FEM operators");
                }
            }
        }
    }
}

void fixed_q_cartesian_sideband_matches_finite_air_reference(
    int input_harmonic, bool rotated, double modulation_q = 0.11e9)
{
    using fullmag::fem::nonlinear::WaveguideOrbitField;
    constexpr double carrier_k0 = 0.63e9;
    const double sideband_k = modulation_q + input_harmonic * carrier_k0;
    const double wrong_unshifted_k = modulation_q;

    auto problem = make_problem(carrier_k0);
    if (rotated) {
        problem.frame_e_u_xyz = {0, 1, 0};
        problem.frame_e_v_xyz = {0, 0, 1};
        problem.frame_axis_xyz = {1, 0, 0};
    }
    const auto global = [rotated](std::size_t component) {
        return rotated ? (component + 1) % 3 : component;
    };
    WaveguideOrbitField field(problem);
    std::string error;
    const bool prepared = field.prepare(error);
    require(prepared, error.c_str());
    std::vector<double> phases(kPhaseCount);
    std::vector<Complex> perturbation(kPhaseCount * kMagneticNodeCount * 3u);
    std::vector<Complex> effective_field(perturbation.size());
    std::array<Complex, 3u * kNodeCount> dense_mode{};
    const std::array<Complex, 3u> amplitude{
        Complex(0.31, -0.07), Complex(-0.19, 0.13), Complex(0.23, 0.11)};
    const auto &active_nodes = field.magnetic_nodes();
    for (std::size_t spin = 0u; spin < active_nodes.size(); ++spin) {
        const std::size_t dense = 3u * static_cast<std::size_t>(active_nodes[spin]);
        std::copy(amplitude.begin(), amplitude.end(), dense_mode.begin() +
            static_cast<std::ptrdiff_t>(dense));
    }
    for (std::size_t phase = 0u; phase < kPhaseCount; ++phase) {
        phases[phase] = kTwoPi * (static_cast<double>(phase) + (rotated ? 0.37 : 0.0)) /
            static_cast<double>(kPhaseCount);
        const Complex temporal_mode = std::exp(Complex(
            0.0, static_cast<double>(input_harmonic) * phases[phase]));
        for (std::size_t spin = 0u; spin < kMagneticNodeCount; ++spin) {
            for (std::size_t component = 0u; component < 3u; ++component) {
                perturbation[3u * (phase * kMagneticNodeCount + spin) + global(component)] =
                    temporal_mode * amplitude[component];
            }
        }
    }
    std::array<char, 512> callback_error{};
    require(field.evaluate_bloch_linearized_batch(
                modulation_q, kPhaseCount, kMagneticNodeCount,
                phases.data(), perturbation.data(), effective_field.data(),
                callback_error.data(), callback_error.size()), callback_error.data());
    const bool paired = modulation_q == 0.0 || modulation_q == 0.5 * carrier_k0;
    require(field.poisson_assembly_count() == (paired ? kPhaseCount / 2u + 1u : kPhaseCount),
            "equal absolute sideband wave numbers must share one finite-air matrix");
    if (modulation_q == 0.0) {
        // A shorter real grid uses a subset of the same operators. Returning
        // to the original grid must not rebuild them either.
        const std::size_t assembled = field.poisson_assembly_count();
        for (const std::size_t count : {kPhaseCount / 2u, kPhaseCount}) {
            std::vector<double> phase_grid(count);
            std::vector<double> m(3u * count * kMagneticNodeCount);
            std::vector<double> h(m.size());
            for (std::size_t j = 0u; j < count; ++j) {
                phase_grid[j] = kTwoPi * static_cast<double>(j) / static_cast<double>(count);
                for (std::size_t spin = 0u; spin < kMagneticNodeCount; ++spin) {
                    m[3u * (j * kMagneticNodeCount + spin)] = 1.0;
                }
            }
            require(field.evaluate_batch(count, kMagneticNodeCount, phase_grid.data(),
                        m.data(), h.data(), callback_error.data(), callback_error.size()),
                    callback_error.data());
            require(field.poisson_assembly_count() == assembled,
                    "real and Gamma complex grids must reuse the prepared harmonic operators");
        }
    }

    const auto expected = independent_finite_air_p1_field_mode(sideband_k, dense_mode);
    const auto wrong = independent_finite_air_p1_field_mode(
        wrong_unshifted_k, dense_mode);
    double sideband_difference = 0.0;
    for (std::size_t phase = 0u; phase < kPhaseCount; ++phase) {
        const Complex temporal_mode = std::exp(Complex(
            0.0, static_cast<double>(input_harmonic) * phases[phase]));
        for (std::size_t spin = 0u; spin < kMagneticNodeCount; ++spin) {
            for (std::size_t component = 0u; component < 3u; ++component) {
                const Complex actual = effective_field[
                    3u * (phase * kMagneticNodeCount + spin) + global(component)];
                const Complex exact = temporal_mode * expected[
                    3u * spin + component];
                const double scale = std::max({1.0, std::abs(actual), std::abs(exact)});
                require(std::abs(actual - exact) <= 5.0e-8 * scale,
                        "fixed-Q Cartesian sideband differs from independent finite-air P1 assembly");
                sideband_difference = std::max(sideband_difference,
                    std::abs(expected[3u * spin + component] -
                             wrong[3u * spin + component]));
            }
        }
    }
    require(sideband_difference > 1.0e-3,
            "fixture must distinguish Q+h*k0 from the unshifted Q operator");
}

void full_vector_field_matches_finite_air_reference_for_signed_k_and_dc()
{
    constexpr double k0 = 0.63e9;
    const auto positive = evaluate_with_provider(k0, true);
    const auto negative = evaluate_with_provider(-k0, true);
    const auto dc = evaluate_with_provider(0.0, true);
    compare_with_independent_finite_air_oracle(positive, k0);
    compare_with_independent_finite_air_oracle(negative, -k0);
    compare_with_independent_finite_air_oracle(dc, 0.0);

    for (std::size_t phase = 0u; phase < kPhaseCount; ++phase) {
        for (std::size_t spin = 0u; spin < kMagneticNodeCount; ++spin) {
            const double hz = dc.field_aos[
                3u * (phase * kMagneticNodeCount + spin) + 2u];
            require(hz == 0.0,
                    "the longitudinal demagnetizing field must be exactly zero at k=0");
        }
    }
}

void transverse_source_has_the_correct_longitudinal_sign_for_signed_k()
{
    constexpr double k0 = 0.63e9;
    const auto positive = evaluate_with_provider(k0, false);
    const auto negative = evaluate_with_provider(-k0, false);
    compare_with_independent_finite_air_oracle(positive, k0);
    compare_with_independent_finite_air_oracle(negative, -k0);

    require(maximum_absolute_component(positive, 2u) > 1.0e-3,
            "transverse magnetization must induce a nonzero longitudinal field at finite k");
    for (std::size_t phase = 0u; phase < kPhaseCount; ++phase) {
        for (std::size_t spin = 0u; spin < kMagneticNodeCount; ++spin) {
            const std::size_t index = 3u * (phase * kMagneticNodeCount + spin);
            const double transverse_scale = std::max({
                1.0, std::abs(positive.field_aos[index]),
                std::abs(negative.field_aos[index])});
            const double second_transverse_scale = std::max({
                1.0, std::abs(positive.field_aos[index + 1u]),
                std::abs(negative.field_aos[index + 1u])});
            const double axial_scale = std::max({
                1.0, std::abs(positive.field_aos[index + 2u]),
                std::abs(negative.field_aos[index + 2u])});
            require(std::abs(positive.field_aos[index] -
                             negative.field_aos[index]) <= 3.0e-8 * transverse_scale,
                    "transverse demag must be even under k reversal for transverse-only m");
            require(std::abs(positive.field_aos[index + 1u] -
                             negative.field_aos[index + 1u]) <=
                        3.0e-8 * second_transverse_scale,
                    "second transverse demag component must be even under k reversal");
            require(std::abs(positive.field_aos[index + 2u] +
                             negative.field_aos[index + 2u]) <= 3.0e-8 * axial_scale,
                    "longitudinal demag must reverse sign under k reversal");
        }
    }
}

} // namespace

int main()
{
    full_vector_field_matches_finite_air_reference_for_signed_k_and_dc();
    transverse_source_has_the_correct_longitudinal_sign_for_signed_k();
    nyquist_retains_the_even_axial_demagnetizing_field();
    fixed_q_cartesian_sideband_matches_finite_air_reference(-2, false);
    fixed_q_cartesian_sideband_matches_finite_air_reference(3, true);
    fixed_q_cartesian_sideband_matches_finite_air_reference(-2, true, 0.0);
    fixed_q_cartesian_sideband_matches_finite_air_reference(3, false, 0.315e9);
    return 0;
}
