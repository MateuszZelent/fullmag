#include "cpu/frequency_domain/nonlinear/waveguide_orbit_field.hpp"

#ifndef FULLMAG_HAS_MFEM_STACK
#define FULLMAG_HAS_MFEM_STACK 0
#endif

#if FULLMAG_HAS_MFEM_STACK
#include <mfem.hpp>
#endif

#include <algorithm>
#include <cmath>
#include <complex>
#include <cstdio>
#include <cstring>
#include <exception>
#include <limits>
#include <map>
#include <memory>
#include <queue>
#include <set>
#include <string>
#include <type_traits>
#include <utility>
#include <vector>

namespace fullmag::fem::nonlinear {
namespace {

constexpr double kMu0 = 1.2566370614359173e-6;
constexpr double kTwoPi = 6.283185307179586476925286766559;
constexpr double kFrameTolerance = 1.0e-12;
constexpr double kCgRelativeTolerance = 1.0e-12;
constexpr int kCgMaximumIterations = 2000;
using Complex = std::complex<double>;

void copy_error(char *destination, std::size_t capacity, const char *message) noexcept
{
    if (destination == nullptr || capacity == 0u) {
        return;
    }
    const char *source = message == nullptr ? "waveguide FEM orbit field failed" : message;
    std::snprintf(destination, capacity, "%s", source);
}

void copy_error(char *destination, std::size_t capacity, const std::string &message) noexcept
{
    copy_error(destination, capacity, message.c_str());
}

bool checked_product(std::size_t a, std::size_t b, std::size_t &out) noexcept
{
    if (a != 0u && b > std::numeric_limits<std::size_t>::max() / a) {
        return false;
    }
    out = a * b;
    return true;
}

double dot3(const std::array<double, 3> &a, const std::array<double, 3> &b) noexcept
{
    return a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
}

std::array<double, 3> cross3(
    const std::array<double, 3> &a,
    const std::array<double, 3> &b) noexcept
{
    return {
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    };
}

bool finite3(const std::array<double, 3> &value) noexcept
{
    return std::isfinite(value[0]) && std::isfinite(value[1]) &&
        std::isfinite(value[2]);
}

double triangle_mass_entry(double area, int row, int column) noexcept
{
    return area * (row == column ? 1.0 / 6.0 : 1.0 / 12.0);
}

struct TriangleData {
    std::array<std::uint32_t, 3> nodes{};
    std::array<int, 3> spins{{-1, -1, -1}};
    double area_m2 = 0.0;
    std::array<std::array<double, 2>, 3> gradient_per_m{};
    double ms_a_per_m = 0.0;
    double exchange_a_j_per_m = 0.0;
    double uniaxial_k1_j_per_m3 = 0.0;
    std::array<double, 3> uniaxial_axis_local{};
    bool magnetic = false;
};

#if FULLMAG_HAS_MFEM_STACK

static_assert(std::is_same_v<mfem::real_t, double>,
              "WaveguideOrbitField requires the MFEM FP64 scalar build");

struct SparseSolveSystem {
    std::unique_ptr<mfem::SparseMatrix> matrix;
    std::unique_ptr<mfem::GSSmoother> preconditioner;
    std::unique_ptr<mfem::CGSolver> solver;

    bool initialize(std::unique_ptr<mfem::SparseMatrix> op, std::string &error)
    {
        if (op == nullptr || op->Height() <= 0 || op->Height() != op->Width()) {
            error = "waveguide P1 sparse solve needs a nonempty square operator";
            return false;
        }
        matrix = std::move(op);
        preconditioner = std::make_unique<mfem::GSSmoother>(*matrix);
        solver = std::make_unique<mfem::CGSolver>();
        solver->SetRelTol(kCgRelativeTolerance);
        solver->SetAbsTol(0.0);
        solver->SetMaxIter(kCgMaximumIterations);
        solver->SetPrintLevel(0);
        solver->SetPreconditioner(*preconditioner);
        solver->SetOperator(*matrix);
        return true;
    }

    bool solve(
        const mfem::Vector &rhs,
        mfem::Vector &solution,
        mfem::Vector &residual,
        const char *label,
        std::string &error) const
    {
        if (solver == nullptr || rhs.Size() != matrix->Height() ||
            solution.Size() != rhs.Size() || residual.Size() != rhs.Size()) {
            error = std::string(label) + " sparse solve received an inconsistent vector";
            return false;
        }
        solution = 0.0;
        const double rhs_norm = rhs.Norml2();
        if (!std::isfinite(rhs_norm)) {
            error = std::string(label) + " right-hand side is non-finite";
            return false;
        }
        if (rhs_norm == 0.0) {
            return true;
        }

        solver->Mult(rhs, solution);
        if (!solver->GetConverged() || !std::isfinite(solution.Norml2())) {
            error = std::string(label) + " MFEM conjugate-gradient solve did not converge";
            return false;
        }
        matrix->Mult(solution, residual);
        residual -= rhs;
        const double residual_norm = residual.Norml2();
        if (!std::isfinite(residual_norm) ||
            !std::isfinite(residual_norm / rhs_norm) ||
            residual_norm / rhs_norm > 1.0e-10) {
            error = std::string(label) + " MFEM sparse solve failed its residual check";
            return false;
        }
        return true;
    }
};

#endif

} // namespace

struct WaveguideOrbitField::Impl {
    explicit Impl(const WaveguideOrbitFieldProblem &input) : problem(input) {}

    WaveguideOrbitFieldProblem problem;
    bool prepared = false;
    std::array<std::array<double, 3>, 3> frame_local_to_global{};
    std::vector<double> nodes_uv_m;
    std::vector<TriangleData> triangles;
    std::vector<std::uint32_t> magnetic_nodes;
    std::vector<int> node_to_spin;
    std::vector<double> spin_action_j_s_per_m;
    std::vector<double> bias_local_a_per_m;
    std::vector<int> potential_dof_by_node;
    std::size_t free_potential_dof_count = 0u;
    bool exchange_enabled = false;
    bool anisotropy_enabled = false;

#if FULLMAG_HAS_MFEM_STACK
    std::unique_ptr<SparseSolveSystem> magnetic_mass_system;
    std::unique_ptr<mfem::SparseMatrix> exchange_stiffness;
    std::unique_ptr<mfem::SparseMatrix> exchange_mass;
    std::vector<std::unique_ptr<SparseSolveSystem>> poisson_bank;

    std::size_t phase_count = 0u;
    std::size_t mode_count = 0u;
    std::vector<Complex> phase_twiddle;
    std::vector<Complex> magnetization_mode;
    std::vector<Complex> field_rhs_mode;
    std::vector<Complex> effective_field_mode;
    std::vector<Complex> potential_rhs_mode;
    std::vector<Complex> potential_node_mode;
    std::vector<double> local_field_aos;

    std::size_t bloch_phase_count = 0u;
    std::size_t bloch_mode_count = 0u;
    double bloch_modulation_q_rad_per_m = 0.0;
    std::vector<Complex> bloch_phase_twiddle;
    std::vector<Complex> bloch_field_modes;
    std::vector<std::unique_ptr<SparseSolveSystem>> bloch_poisson_bank;

    mfem::Vector magnetic_input_real;
    mfem::Vector magnetic_input_imag;
    mfem::Vector exchange_stiffness_real;
    mfem::Vector exchange_stiffness_imag;
    mfem::Vector exchange_mass_real;
    mfem::Vector exchange_mass_imag;
    mfem::Vector mass_rhs_real;
    mfem::Vector mass_rhs_imag;
    mfem::Vector mass_solution_real;
    mfem::Vector mass_solution_imag;
    mfem::Vector mass_residual;

    mfem::Vector potential_rhs_real;
    mfem::Vector potential_rhs_imag;
    mfem::Vector potential_solution_real;
    mfem::Vector potential_solution_imag;
    mfem::Vector potential_residual;
#endif

    bool interrupted() const noexcept
    {
        return problem.should_interrupt != nullptr &&
            problem.should_interrupt(problem.interrupt_user_context);
    }

    bool validate_frame(std::string &error)
    {
        const std::array<std::array<double, 3>, 3> requested{
            problem.frame_e_u_xyz,
            problem.frame_e_v_xyz,
            problem.frame_axis_xyz,
        };
        for (std::size_t axis = 0u; axis < requested.size(); ++axis) {
            const auto &vector = requested[axis];
            if (!finite3(vector)) {
                error = "waveguide local-frame axes must be finite";
                return false;
            }
            const double norm = std::hypot(std::hypot(vector[0], vector[1]), vector[2]);
            if (!std::isfinite(norm) || norm <= 0.0 ||
                std::abs(norm - 1.0) > kFrameTolerance) {
                error = "waveguide local-frame axes must have unit length";
                return false;
            }
            frame_local_to_global[axis] = {
                vector[0] / norm, vector[1] / norm, vector[2] / norm};
        }

        if (std::abs(dot3(frame_local_to_global[0], frame_local_to_global[1])) >
                kFrameTolerance ||
            std::abs(dot3(frame_local_to_global[0], frame_local_to_global[2])) >
                kFrameTolerance ||
            std::abs(dot3(frame_local_to_global[1], frame_local_to_global[2])) >
                kFrameTolerance) {
            error = "waveguide local-frame axes must be orthogonal";
            return false;
        }
        const double determinant = dot3(
            frame_local_to_global[0],
            cross3(frame_local_to_global[1], frame_local_to_global[2]));
        if (!std::isfinite(determinant) || determinant <= 0.0 ||
            std::abs(determinant - 1.0) > kFrameTolerance) {
            error = "waveguide local frame must be right-handed";
            return false;
        }
        return true;
    }

    bool validate_phase_grid(
        std::size_t count,
        const double *phases,
        std::string &error) const
    {
        if (count == 0u || phases == nullptr) {
            error = "waveguide field batch requires at least one phase";
            return false;
        }
        for (std::size_t phase = 0u; phase < count; ++phase) {
            if (!std::isfinite(phases[phase])) {
                error = "waveguide field phase grid contains a non-finite value";
                return false;
            }
        }
        if (count == 1u) {
            return true;
        }
        const double step = kTwoPi / static_cast<double>(count);
        const double tolerance = 128.0 * std::numeric_limits<double>::epsilon() *
            std::max(1.0, step);
        for (std::size_t phase = 0u; phase < count; ++phase) {
            const std::size_t next = (phase + 1u) % count;
            double difference = phases[next] - phases[phase];
            if (next == 0u) {
                difference += kTwoPi;
            }
            difference = std::fmod(difference, kTwoPi);
            if (difference <= 0.0) {
                difference += kTwoPi;
            }
            if (!std::isfinite(difference) ||
                std::abs(difference - step) > tolerance) {
                error = "waveguide FEM orbit field requires an equally spaced periodic phase grid";
                return false;
            }
        }
        return true;
    }

    bool validate_and_build_geometry(std::string &error)
    {
        if (problem.node_count < 3u || problem.triangle_count == 0u ||
            problem.nodes_uv_m == nullptr || problem.triangle_nodes == nullptr ||
            problem.magnetic_element_mask == nullptr ||
            problem.saturation_magnetization_a_per_m_by_element == nullptr ||
            problem.exchange_a_j_per_m_by_element == nullptr) {
            error = "waveguide P1 field requires nodes, triangles, magnetic markers, Ms, and exchange";
            return false;
        }
        if (problem.node_count > static_cast<std::size_t>(
                std::numeric_limits<std::uint32_t>::max()) ||
            problem.node_count > static_cast<std::size_t>(
                std::numeric_limits<int>::max()) ||
            problem.triangle_count > static_cast<std::size_t>(
                std::numeric_limits<int>::max())) {
            error = "waveguide P1 mesh exceeds the supported MFEM sparse-index range";
            return false;
        }
        if ((problem.outer_dirichlet_edge_count != 0u &&
             problem.outer_dirichlet_edges == nullptr) ||
            (problem.demag_enabled && problem.outer_dirichlet_edge_count == 0u)) {
            error = "finite-air demagnetization requires explicit outer Dirichlet edges";
            return false;
        }
        if ((problem.uniaxial_k1_j_per_m3_by_element == nullptr) !=
            (problem.uniaxial_axis_xyz_by_element == nullptr)) {
            error = "uniaxial K1 and its axis must be supplied together";
            return false;
        }

        std::size_t coordinate_count = 0u;
        if (!checked_product(problem.node_count, 2u, coordinate_count)) {
            error = "waveguide node-coordinate shape overflows";
            return false;
        }
        nodes_uv_m.assign(problem.nodes_uv_m, problem.nodes_uv_m + coordinate_count);
        for (double coordinate : nodes_uv_m) {
            if (!std::isfinite(coordinate)) {
                error = "waveguide cross-section coordinates must be finite";
                return false;
            }
        }

        if (!std::isfinite(problem.wave_number_rad_per_m) ||
            !std::isfinite(problem.gamma0_m_per_a_s) ||
            problem.gamma0_m_per_a_s <= 0.0 ||
            !finite3(problem.uniform_bias_a_per_m_xyz)) {
            error = "waveguide k, gamma0, and uniform bias must be finite with gamma0 positive";
            return false;
        }
        if (problem.nodal_bias_a_per_m_xyz != nullptr) {
            std::size_t bias_count = 0u;
            if (!checked_product(problem.node_count, 3u, bias_count)) {
                error = "waveguide nodal-bias shape overflows";
                return false;
            }
            for (std::size_t index = 0u; index < bias_count; ++index) {
                if (!std::isfinite(problem.nodal_bias_a_per_m_xyz[index])) {
                    error = "waveguide nodal bias field must be finite";
                    return false;
                }
            }
        }

        if (!validate_frame(error)) {
            return false;
        }

        triangles.resize(problem.triangle_count);
        node_to_spin.assign(problem.node_count, -1);
        std::vector<std::uint8_t> node_used(problem.node_count, 0u);
        std::vector<std::vector<std::uint32_t>> node_neighbors(problem.node_count);
        std::map<std::pair<std::uint32_t, std::uint32_t>, std::size_t> edge_incidence;

        const bool has_uniaxial =
            problem.uniaxial_k1_j_per_m3_by_element != nullptr;
        bool has_nonzero_interfacial_dmi = false;
        bool has_nonzero_bulk_dmi = false;
        std::vector<std::uint8_t> magnetic_node_marker(problem.node_count, 0u);

        for (std::size_t element = 0u; element < problem.triangle_count; ++element) {
            TriangleData &triangle = triangles[element];
            const std::uint8_t marker = problem.magnetic_element_mask[element];
            if (marker > 1u) {
                error = "waveguide magnetic-element markers must be boolean";
                return false;
            }
            triangle.magnetic = marker != 0u;
            for (int local = 0; local < 3; ++local) {
                const std::uint32_t node = problem.triangle_nodes[3u * element +
                    static_cast<std::size_t>(local)];
                if (node >= problem.node_count) {
                    error = "waveguide triangle references an out-of-range node";
                    return false;
                }
                triangle.nodes[static_cast<std::size_t>(local)] = node;
                node_used[node] = 1u;
            }
            if (triangle.nodes[0] == triangle.nodes[1] ||
                triangle.nodes[1] == triangle.nodes[2] ||
                triangle.nodes[2] == triangle.nodes[0]) {
                error = "waveguide P1 triangle contains duplicate node indices";
                return false;
            }

            for (int side = 0; side < 3; ++side) {
                std::uint32_t first = triangle.nodes[static_cast<std::size_t>(side)];
                std::uint32_t second = triangle.nodes[static_cast<std::size_t>((side + 1) % 3)];
                if (first > second) {
                    std::swap(first, second);
                }
                const auto incidence = ++edge_incidence[{first, second}];
                if (incidence > 2u) {
                    error = "waveguide edge is incident to more than two triangles";
                    return false;
                }
                node_neighbors[first].push_back(second);
                node_neighbors[second].push_back(first);
            }

            const double *p0 = nodes_uv_m.data() + 2u * triangle.nodes[0];
            const double *p1 = nodes_uv_m.data() + 2u * triangle.nodes[1];
            const double *p2 = nodes_uv_m.data() + 2u * triangle.nodes[2];
            const double determinant =
                (p1[0] - p0[0]) * (p2[1] - p0[1]) -
                (p2[0] - p0[0]) * (p1[1] - p0[1]);
            triangle.area_m2 = 0.5 * std::abs(determinant);
            if (!std::isfinite(determinant) || !std::isfinite(triangle.area_m2) ||
                triangle.area_m2 <= 0.0) {
                error = "waveguide P1 triangle is degenerate or has non-finite area";
                return false;
            }
            const auto &n = triangle.nodes;
            triangle.gradient_per_m = {{
                {{(nodes_uv_m[2u * n[1] + 1u] - nodes_uv_m[2u * n[2] + 1u]) / determinant,
                  (nodes_uv_m[2u * n[2]] - nodes_uv_m[2u * n[1]]) / determinant}},
                {{(nodes_uv_m[2u * n[2] + 1u] - nodes_uv_m[2u * n[0] + 1u]) / determinant,
                  (nodes_uv_m[2u * n[0]] - nodes_uv_m[2u * n[2]]) / determinant}},
                {{(nodes_uv_m[2u * n[0] + 1u] - nodes_uv_m[2u * n[1] + 1u]) / determinant,
                  (nodes_uv_m[2u * n[1]] - nodes_uv_m[2u * n[0]]) / determinant}},
            }};
            for (const auto &gradient : triangle.gradient_per_m) {
                if (!std::isfinite(gradient[0]) || !std::isfinite(gradient[1])) {
                    error = "waveguide P1 triangle gradient is not representable in FP64";
                    return false;
                }
            }

            triangle.ms_a_per_m =
                problem.saturation_magnetization_a_per_m_by_element[element];
            triangle.exchange_a_j_per_m =
                problem.exchange_a_j_per_m_by_element[element];
            if (!std::isfinite(triangle.ms_a_per_m) ||
                !std::isfinite(triangle.exchange_a_j_per_m) ||
                triangle.ms_a_per_m < 0.0 || triangle.exchange_a_j_per_m < 0.0) {
                error = "waveguide Ms and exchange coefficients must be finite and nonnegative";
                return false;
            }
            if (triangle.magnetic &&
                (triangle.ms_a_per_m <= 0.0 || triangle.exchange_a_j_per_m < 0.0)) {
                error = "magnetic waveguide triangles require positive Ms";
                return false;
            }
            if (triangle.magnetic) {
                for (std::uint32_t node : triangle.nodes) {
                    magnetic_node_marker[node] = 1u;
                }
            }

            if (has_uniaxial) {
                triangle.uniaxial_k1_j_per_m3 =
                    problem.uniaxial_k1_j_per_m3_by_element[element];
                if (!std::isfinite(triangle.uniaxial_k1_j_per_m3)) {
                    error = "waveguide uniaxial K1 coefficient must be finite";
                    return false;
                }
                const double *axis_global =
                    problem.uniaxial_axis_xyz_by_element + 3u * element;
                const std::array<double, 3> axis{
                    axis_global[0], axis_global[1], axis_global[2]};
                if (!finite3(axis)) {
                    error = "waveguide uniaxial axis must be finite";
                    return false;
                }
                const double axis_norm = std::hypot(
                    std::hypot(axis[0], axis[1]), axis[2]);
                if (triangle.magnetic && triangle.uniaxial_k1_j_per_m3 != 0.0 &&
                    (!std::isfinite(axis_norm) || axis_norm <= 0.0)) {
                    error = "nonzero uniaxial K1 requires a nonzero axis";
                    return false;
                }
                if (axis_norm > 0.0) {
                    const std::array<double, 3> normalized_axis{
                        axis[0] / axis_norm, axis[1] / axis_norm, axis[2] / axis_norm};
                    for (std::size_t local_axis = 0u; local_axis < 3u; ++local_axis) {
                        triangle.uniaxial_axis_local[local_axis] =
                            dot3(frame_local_to_global[local_axis], normalized_axis);
                    }
                    const double local_norm = std::hypot(
                        std::hypot(triangle.uniaxial_axis_local[0],
                                   triangle.uniaxial_axis_local[1]),
                        triangle.uniaxial_axis_local[2]);
                    if (!std::isfinite(local_norm) || local_norm <= 0.0) {
                        error = "waveguide uniaxial axis could not be represented in the local frame";
                        return false;
                    }
                    for (double &component : triangle.uniaxial_axis_local) {
                        component /= local_norm;
                    }
                }
            }

            const auto check_dmi = [&](const double *values, bool &nonzero,
                                       const char *name) -> bool {
                if (values == nullptr) {
                    return true;
                }
                const double value = values[element];
                if (!std::isfinite(value)) {
                    error = std::string("waveguide ") + name + " coefficient must be finite";
                    return false;
                }
                if (triangle.magnetic && value != 0.0) {
                    nonzero = true;
                }
                return true;
            };
            if (!check_dmi(problem.interfacial_dmi_j_per_m2_by_element,
                           has_nonzero_interfacial_dmi, "interfacial DMI") ||
                !check_dmi(problem.bulk_dmi_j_per_m2_by_element,
                           has_nonzero_bulk_dmi, "bulk DMI")) {
                return false;
            }
        }

        for (std::size_t node = 0u; node < problem.node_count; ++node) {
            if (node_used[node] == 0u) {
                error = "waveguide cross-section contains an unreferenced node";
                return false;
            }
            if (magnetic_node_marker[node] != 0u) {
                node_to_spin[node] = static_cast<int>(magnetic_nodes.size());
                magnetic_nodes.push_back(static_cast<std::uint32_t>(node));
            }
        }
        if (magnetic_nodes.empty()) {
            error = "waveguide field operator requires at least one magnetic P1 node";
            return false;
        }

        if (has_nonzero_interfacial_dmi || has_nonzero_bulk_dmi) {
            error = "waveguide orbit provider does not yet implement the requested DMI variational form";
            return false;
        }
        exchange_enabled = false;
        anisotropy_enabled = false;
        for (TriangleData &triangle : triangles) {
            if (!triangle.magnetic) {
                continue;
            }
            for (int local = 0; local < 3; ++local) {
                triangle.spins[static_cast<std::size_t>(local)] =
                    node_to_spin[triangle.nodes[static_cast<std::size_t>(local)]];
            }
            exchange_enabled = exchange_enabled || triangle.exchange_a_j_per_m > 0.0;
            anisotropy_enabled = anisotropy_enabled ||
                triangle.uniaxial_k1_j_per_m3 != 0.0;
        }

        std::vector<std::uint8_t> dirichlet_node(problem.node_count, 0u);
        if (problem.demag_enabled) {
            std::set<std::pair<std::uint32_t, std::uint32_t>> seen_edges;
            for (std::size_t edge = 0u;
                 edge < problem.outer_dirichlet_edge_count;
                 ++edge) {
                std::uint32_t first = problem.outer_dirichlet_edges[2u * edge];
                std::uint32_t second = problem.outer_dirichlet_edges[2u * edge + 1u];
                if (first >= problem.node_count || second >= problem.node_count ||
                    first == second) {
                    error = "waveguide outer Dirichlet edge has invalid node indices";
                    return false;
                }
                if (first > second) {
                    std::swap(first, second);
                }
                if (!seen_edges.insert({first, second}).second) {
                    error = "waveguide outer Dirichlet edge is duplicated";
                    return false;
                }
                const auto incidence = edge_incidence.find({first, second});
                if (incidence == edge_incidence.end() || incidence->second != 1u) {
                    error = "waveguide Dirichlet edge is not a boundary edge of the supplied mesh";
                    return false;
                }
                dirichlet_node[first] = 1u;
                dirichlet_node[second] = 1u;
            }

            std::vector<std::uint8_t> visited(problem.node_count, 0u);
            for (std::size_t start = 0u; start < problem.node_count; ++start) {
                if (visited[start] != 0u) {
                    continue;
                }
                std::queue<std::uint32_t> queue;
                queue.push(static_cast<std::uint32_t>(start));
                visited[start] = 1u;
                bool component_has_dirichlet = false;
                while (!queue.empty()) {
                    const std::uint32_t node = queue.front();
                    queue.pop();
                    component_has_dirichlet =
                        component_has_dirichlet || dirichlet_node[node] != 0u;
                    for (std::uint32_t neighbor : node_neighbors[node]) {
                        if (visited[neighbor] == 0u) {
                            visited[neighbor] = 1u;
                            queue.push(neighbor);
                        }
                    }
                }
                if (!component_has_dirichlet) {
                    error = "each finite-air mesh component needs an outer Dirichlet edge for exact dc";
                    return false;
                }
            }
        }

        potential_dof_by_node.assign(problem.node_count, -1);
        for (std::size_t node = 0u; node < problem.node_count; ++node) {
            if (problem.demag_enabled && dirichlet_node[node] == 0u) {
                potential_dof_by_node[node] =
                    static_cast<int>(free_potential_dof_count++);
            }
        }
        if (problem.demag_enabled && free_potential_dof_count == 0u) {
            error = "finite-air P1 potential mesh needs at least one non-Dirichlet node";
            return false;
        }
        if (free_potential_dof_count > static_cast<std::size_t>(
                std::numeric_limits<int>::max())) {
            error = "waveguide potential mesh exceeds the MFEM sparse-index range";
            return false;
        }

        const std::size_t magnetic_count = magnetic_nodes.size();
        spin_action_j_s_per_m.assign(magnetic_count, 0.0);
        bias_local_a_per_m.assign(3u * magnetic_count, 0.0);
        for (std::size_t spin = 0u; spin < magnetic_count; ++spin) {
            const std::uint32_t node = magnetic_nodes[spin];
            std::array<double, 3> bias = problem.uniform_bias_a_per_m_xyz;
            if (problem.nodal_bias_a_per_m_xyz != nullptr) {
                for (std::size_t component = 0u; component < 3u; ++component) {
                    bias[component] += problem.nodal_bias_a_per_m_xyz[
                        3u * static_cast<std::size_t>(node) + component];
                }
            }
            for (std::size_t local_axis = 0u; local_axis < 3u; ++local_axis) {
                bias_local_a_per_m[3u * spin + local_axis] =
                    dot3(frame_local_to_global[local_axis], bias);
            }
        }

        for (const TriangleData &triangle : triangles) {
            if (!triangle.magnetic) {
                continue;
            }
            const double nodal_action =
                kMu0 * triangle.ms_a_per_m / problem.gamma0_m_per_a_s *
                triangle.area_m2 / 3.0;
            if (!std::isfinite(nodal_action) || nodal_action <= 0.0) {
                error = "waveguide Ms-weighted action is non-finite or nonpositive";
                return false;
            }
            for (int local = 0; local < 3; ++local) {
                const int spin = triangle.spins[static_cast<std::size_t>(local)];
                spin_action_j_s_per_m[static_cast<std::size_t>(spin)] += nodal_action;
            }
        }
        for (double weight : spin_action_j_s_per_m) {
            if (!std::isfinite(weight) || weight <= 0.0) {
                error = "each active waveguide node needs a positive Ms-weighted action weight";
                return false;
            }
        }

        if (!assemble_sparse_operators(error)) {
            return false;
        }

        prepared = true;
        return true;
    }

#if FULLMAG_HAS_MFEM_STACK
    bool assemble_sparse_operators(std::string &error)
    {
        const int magnetic_size = static_cast<int>(magnetic_nodes.size());
        auto mass = std::make_unique<mfem::SparseMatrix>(magnetic_size);
        std::unique_ptr<mfem::SparseMatrix> exchange_k;
        std::unique_ptr<mfem::SparseMatrix> exchange_m;
        if (exchange_enabled) {
            exchange_k = std::make_unique<mfem::SparseMatrix>(magnetic_size);
            exchange_m = std::make_unique<mfem::SparseMatrix>(magnetic_size);
        }

        for (const TriangleData &triangle : triangles) {
            if (!triangle.magnetic) {
                continue;
            }
            for (int row = 0; row < 3; ++row) {
                const int row_spin = triangle.spins[static_cast<std::size_t>(row)];
                for (int column = 0; column < 3; ++column) {
                    const int column_spin = triangle.spins[static_cast<std::size_t>(column)];
                    const double p1_mass = triangle_mass_entry(
                        triangle.area_m2, row, column);
                    const double weighted_mass = triangle.ms_a_per_m * p1_mass;
                    if (!std::isfinite(weighted_mass)) {
                        error = "waveguide Ms-weighted P1 mass entry is non-finite";
                        return false;
                    }
                    mass->Add(row_spin, column_spin, weighted_mass);
                    if (exchange_enabled && triangle.exchange_a_j_per_m > 0.0) {
                        const auto &grad_row =
                            triangle.gradient_per_m[static_cast<std::size_t>(row)];
                        const auto &grad_column =
                            triangle.gradient_per_m[static_cast<std::size_t>(column)];
                        const double stiffness = triangle.exchange_a_j_per_m *
                            triangle.area_m2 *
                            (grad_row[0] * grad_column[0] +
                             grad_row[1] * grad_column[1]);
                        const double axial_mass =
                            triangle.exchange_a_j_per_m * p1_mass;
                        if (!std::isfinite(stiffness) || !std::isfinite(axial_mass)) {
                            error = "waveguide exchange P1 operator entry is non-finite";
                            return false;
                        }
                        exchange_k->Add(row_spin, column_spin, stiffness);
                        exchange_m->Add(row_spin, column_spin, axial_mass);
                    }
                }
            }
        }
        mass->Finalize();
        if (exchange_k != nullptr) {
            exchange_k->Finalize();
            exchange_m->Finalize();
        }

        magnetic_mass_system = std::make_unique<SparseSolveSystem>();
        if (!magnetic_mass_system->initialize(std::move(mass), error)) {
            return false;
        }
        exchange_stiffness = std::move(exchange_k);
        exchange_mass = std::move(exchange_m);

        magnetic_input_real.SetSize(magnetic_size);
        magnetic_input_imag.SetSize(magnetic_size);
        exchange_stiffness_real.SetSize(magnetic_size);
        exchange_stiffness_imag.SetSize(magnetic_size);
        exchange_mass_real.SetSize(magnetic_size);
        exchange_mass_imag.SetSize(magnetic_size);
        mass_rhs_real.SetSize(magnetic_size);
        mass_rhs_imag.SetSize(magnetic_size);
        mass_solution_real.SetSize(magnetic_size);
        mass_solution_imag.SetSize(magnetic_size);
        mass_residual.SetSize(magnetic_size);

        if (problem.demag_enabled) {
            potential_rhs_real.SetSize(static_cast<int>(free_potential_dof_count));
            potential_rhs_imag.SetSize(static_cast<int>(free_potential_dof_count));
            potential_solution_real.SetSize(static_cast<int>(free_potential_dof_count));
            potential_solution_imag.SetSize(static_cast<int>(free_potential_dof_count));
            potential_residual.SetSize(static_cast<int>(free_potential_dof_count));
        }
        return true;
    }

    bool ensure_phase_workspace(std::size_t requested_phase_count, std::string &error)
    {
        if (requested_phase_count == phase_count) {
            return true;
        }
        phase_count = 0u;
        mode_count = requested_phase_count / 2u + 1u;
        std::size_t twiddle_count = 0u;
        if (!checked_product(requested_phase_count, mode_count, twiddle_count)) {
            error = "waveguide phase-transform shape overflows";
            mode_count = 0u;
            return false;
        }
        phase_twiddle.assign(twiddle_count, Complex{});
        magnetization_mode.assign(3u * magnetic_nodes.size(), Complex{});
        field_rhs_mode.assign(3u * magnetic_nodes.size(), Complex{});
        effective_field_mode.assign(3u * magnetic_nodes.size(), Complex{});
        potential_node_mode.assign(problem.node_count, Complex{});
        local_field_aos.assign(3u * requested_phase_count * magnetic_nodes.size(), 0.0);
        if (problem.demag_enabled) {
            potential_rhs_mode.assign(free_potential_dof_count, Complex{});
            poisson_bank.clear();
            poisson_bank.resize(mode_count);
            for (std::size_t harmonic = 0u; harmonic < mode_count; ++harmonic) {
                if (!build_poisson_system(harmonic, error)) {
                    poisson_bank.clear();
                    mode_count = 0u;
                    return false;
                }
            }
        } else {
            potential_rhs_mode.clear();
            poisson_bank.clear();
        }
        phase_count = requested_phase_count;
        return true;
    }

    bool build_poisson_system_for_k(
        double wave_number_rad_per_m,
        std::unique_ptr<SparseSolveSystem> &out_system,
        std::string &error)
    {
        const double wave_number_squared = wave_number_rad_per_m * wave_number_rad_per_m;
        if (!std::isfinite(wave_number_rad_per_m) ||
            !std::isfinite(wave_number_squared)) {
            error = "waveguide axial Helmholtz coefficient is not representable";
            return false;
        }
        const int free_count = static_cast<int>(free_potential_dof_count);
        auto op = std::make_unique<mfem::SparseMatrix>(free_count);
        for (const TriangleData &triangle : triangles) {
            for (int row = 0; row < 3; ++row) {
                const int row_dof = potential_dof_by_node[
                    triangle.nodes[static_cast<std::size_t>(row)]];
                if (row_dof < 0) {
                    continue;
                }
                for (int column = 0; column < 3; ++column) {
                    const int column_dof = potential_dof_by_node[
                        triangle.nodes[static_cast<std::size_t>(column)]];
                    if (column_dof < 0) {
                        continue;
                    }
                    const auto &grad_row =
                        triangle.gradient_per_m[static_cast<std::size_t>(row)];
                    const auto &grad_column =
                        triangle.gradient_per_m[static_cast<std::size_t>(column)];
                    const double stiffness = triangle.area_m2 *
                        (grad_row[0] * grad_column[0] +
                         grad_row[1] * grad_column[1]);
                    const double value = stiffness + wave_number_squared *
                        triangle_mass_entry(triangle.area_m2, row, column);
                    if (!std::isfinite(value)) {
                        error = "waveguide finite-air P1 Helmholtz operator is non-finite";
                        return false;
                    }
                    op->Add(row_dof, column_dof, value);
                }
            }
        }
        op->Finalize();
        auto system = std::make_unique<SparseSolveSystem>();
        if (!system->initialize(std::move(op), error)) {
            error = "waveguide finite-air axial k=" +
                std::to_string(wave_number_rad_per_m) + " potential system: " + error;
            return false;
        }
        out_system = std::move(system);
        return true;
    }

    bool build_poisson_system(std::size_t harmonic, std::string &error)
    {
        const double wave_number = harmonic == 0u ? 0.0 :
            static_cast<double>(harmonic) * problem.wave_number_rad_per_m;
        if (!build_poisson_system_for_k(wave_number, poisson_bank[harmonic], error)) {
            error = "waveguide finite-air h=" + std::to_string(harmonic) +
                " potential system: " + error;
            return false;
        }
        return true;
    }

    bool ensure_bloch_phase_workspace(
        std::size_t requested_phase_count,
        double modulation_q_rad_per_m,
        std::string &error)
    {
        if (requested_phase_count < 3u || requested_phase_count % 2u == 0u ||
            !std::isfinite(modulation_q_rad_per_m)) {
            error = "waveguide Bloch field requires a finite Q and an odd phase grid";
            return false;
        }
        if (requested_phase_count == bloch_phase_count &&
            modulation_q_rad_per_m == bloch_modulation_q_rad_per_m) {
            return true;
        }
        if (!ensure_phase_workspace(requested_phase_count, error)) {
            return false;
        }
        bloch_phase_count = 0u;
        bloch_mode_count = requested_phase_count;
        std::size_t twiddle_count = 0u;
        std::size_t field_count = 0u;
        if (!checked_product(requested_phase_count, bloch_mode_count, twiddle_count) ||
            !checked_product(bloch_mode_count, 3u * magnetic_nodes.size(), field_count)) {
            error = "waveguide Bloch Fourier workspace shape overflows";
            bloch_mode_count = 0u;
            return false;
        }
        bloch_phase_twiddle.assign(twiddle_count, Complex{});
        bloch_field_modes.assign(field_count, Complex{});
        bloch_poisson_bank.clear();
        if (problem.demag_enabled) {
            bloch_poisson_bank.resize(bloch_mode_count);
            const long long half = static_cast<long long>(requested_phase_count / 2u);
            for (std::size_t mode = 0u; mode < bloch_mode_count; ++mode) {
                const long long harmonic = static_cast<long long>(mode) - half;
                const double wave_number = modulation_q_rad_per_m +
                    static_cast<double>(harmonic) * problem.wave_number_rad_per_m;
                if (!std::isfinite(wave_number) ||
                    !build_poisson_system_for_k(
                        wave_number, bloch_poisson_bank[mode], error)) {
                    bloch_poisson_bank.clear();
                    bloch_mode_count = 0u;
                    return false;
                }
            }
        }
        bloch_modulation_q_rad_per_m = modulation_q_rad_per_m;
        bloch_phase_count = requested_phase_count;
        return true;
    }

    bool solve_potential_component(
        SparseSolveSystem &system,
        const mfem::Vector &rhs,
        mfem::Vector &solution,
        const char *component,
        std::size_t harmonic,
        std::string &error)
    {
        if (interrupted()) {
            error = "waveguide FEM orbit field evaluation interrupted";
            return false;
        }
        if (!system.solve(rhs, solution, potential_residual, component, error)) {
            error = "waveguide finite-air h=" + std::to_string(harmonic) +
                " potential " + component + " solve: " + error;
            return false;
        }
        if (interrupted()) {
            error = "waveguide FEM orbit field evaluation interrupted";
            return false;
        }
        return true;
    }

    bool evaluate_linearized_fourier_mode(
        const Complex *local_magnetization,
        double wave_number_rad_per_m,
        double axial_derivative_rad_per_m,
        SparseSolveSystem *poisson_system,
        Complex *local_effective_field,
        std::size_t harmonic_index,
        std::string &error)
    {
        const std::size_t spin_count = magnetic_nodes.size();
        const double wave_number_squared =
            wave_number_rad_per_m * wave_number_rad_per_m;
        if (local_magnetization == nullptr || local_effective_field == nullptr ||
            !std::isfinite(wave_number_rad_per_m) ||
            !std::isfinite(axial_derivative_rad_per_m) ||
            !std::isfinite(wave_number_squared) ||
            (problem.demag_enabled && poisson_system == nullptr)) {
            error = "waveguide Bloch field mode has invalid buffers or axial wave number";
            return false;
        }
        std::fill(field_rhs_mode.begin(), field_rhs_mode.end(), Complex{});

        if (exchange_enabled) {
            for (std::size_t component = 0u; component < 3u; ++component) {
                for (std::size_t spin = 0u; spin < spin_count; ++spin) {
                    const Complex value = local_magnetization[3u * spin + component];
                    magnetic_input_real[static_cast<int>(spin)] = value.real();
                    magnetic_input_imag[static_cast<int>(spin)] = value.imag();
                }
                exchange_stiffness->Mult(magnetic_input_real, exchange_stiffness_real);
                exchange_stiffness->Mult(magnetic_input_imag, exchange_stiffness_imag);
                exchange_mass->Mult(magnetic_input_real, exchange_mass_real);
                exchange_mass->Mult(magnetic_input_imag, exchange_mass_imag);
                for (std::size_t spin = 0u; spin < spin_count; ++spin) {
                    const Complex weak_exchange(
                        exchange_stiffness_real[static_cast<int>(spin)] +
                            wave_number_squared * exchange_mass_real[static_cast<int>(spin)],
                        exchange_stiffness_imag[static_cast<int>(spin)] +
                            wave_number_squared * exchange_mass_imag[static_cast<int>(spin)]);
                    field_rhs_mode[3u * spin + component] += (-2.0 / kMu0) * weak_exchange;
                }
            }
        }

        if (anisotropy_enabled) {
            for (const TriangleData &triangle : triangles) {
                if (!triangle.magnetic || triangle.uniaxial_k1_j_per_m3 == 0.0) {
                    continue;
                }
                std::array<Complex, 3> m_dot_axis{};
                for (int local_node = 0; local_node < 3; ++local_node) {
                    const std::size_t spin = static_cast<std::size_t>(
                        triangle.spins[static_cast<std::size_t>(local_node)]);
                    for (std::size_t component = 0u; component < 3u; ++component) {
                        m_dot_axis[static_cast<std::size_t>(local_node)] +=
                            triangle.uniaxial_axis_local[component] *
                            local_magnetization[3u * spin + component];
                    }
                }
                const double coefficient =
                    2.0 * triangle.uniaxial_k1_j_per_m3 / kMu0;
                for (int row = 0; row < 3; ++row) {
                    const std::size_t row_spin = static_cast<std::size_t>(
                        triangle.spins[static_cast<std::size_t>(row)]);
                    Complex projected_value{};
                    for (int column = 0; column < 3; ++column) {
                        projected_value += triangle_mass_entry(
                            triangle.area_m2, row, column) *
                            m_dot_axis[static_cast<std::size_t>(column)];
                    }
                    for (std::size_t component = 0u; component < 3u; ++component) {
                        field_rhs_mode[3u * row_spin + component] +=
                            coefficient * triangle.uniaxial_axis_local[component] *
                            projected_value;
                    }
                }
            }
        }

        if (problem.demag_enabled) {
            std::fill(potential_rhs_mode.begin(), potential_rhs_mode.end(), Complex{});
            for (const TriangleData &triangle : triangles) {
                if (!triangle.magnetic) {
                    continue;
                }
                Complex sum_m_u{};
                Complex sum_m_v{};
                for (int local_node = 0; local_node < 3; ++local_node) {
                    const std::size_t spin = static_cast<std::size_t>(
                        triangle.spins[static_cast<std::size_t>(local_node)]);
                    sum_m_u += local_magnetization[3u * spin];
                    sum_m_v += local_magnetization[3u * spin + 1u];
                }
                for (int row = 0; row < 3; ++row) {
                    const int potential_dof = potential_dof_by_node[
                        triangle.nodes[static_cast<std::size_t>(row)]];
                    if (potential_dof < 0) {
                        continue;
                    }
                    Complex axial_interpolant{};
                    for (int column = 0; column < 3; ++column) {
                        const std::size_t column_spin = static_cast<std::size_t>(
                            triangle.spins[static_cast<std::size_t>(column)]);
                        axial_interpolant += triangle_mass_entry(
                            triangle.area_m2, static_cast<std::size_t>(row),
                            static_cast<std::size_t>(column)) *
                            local_magnetization[3u * column_spin + 2u];
                    }
                    const Complex transverse_source =
                        triangle.ms_a_per_m * triangle.area_m2 / 3.0 *
                        (triangle.gradient_per_m[static_cast<std::size_t>(row)][0] * sum_m_u +
                         triangle.gradient_per_m[static_cast<std::size_t>(row)][1] * sum_m_v);
                    potential_rhs_mode[static_cast<std::size_t>(potential_dof)] +=
                        transverse_source +
                        Complex(0.0, axial_derivative_rad_per_m * triangle.ms_a_per_m) *
                            axial_interpolant;
                }
            }

            for (std::size_t dof = 0u; dof < free_potential_dof_count; ++dof) {
                const Complex rhs = potential_rhs_mode[dof];
                potential_rhs_real[static_cast<int>(dof)] = rhs.real();
                potential_rhs_imag[static_cast<int>(dof)] = rhs.imag();
            }
            if (!solve_potential_component(
                    *poisson_system, potential_rhs_real, potential_solution_real,
                    "real", harmonic_index, error) ||
                !solve_potential_component(
                    *poisson_system, potential_rhs_imag, potential_solution_imag,
                    "imaginary", harmonic_index, error)) {
                return false;
            }
            std::fill(potential_node_mode.begin(), potential_node_mode.end(), Complex{});
            for (std::size_t node = 0u; node < problem.node_count; ++node) {
                const int dof = potential_dof_by_node[node];
                if (dof >= 0) {
                    potential_node_mode[node] = Complex(
                        potential_solution_real[dof], potential_solution_imag[dof]);
                }
            }
            for (const TriangleData &triangle : triangles) {
                if (!triangle.magnetic) {
                    continue;
                }
                std::array<Complex, 2> potential_gradient{};
                for (int local_node = 0; local_node < 3; ++local_node) {
                    const Complex phi = potential_node_mode[
                        triangle.nodes[static_cast<std::size_t>(local_node)]];
                    potential_gradient[0] +=
                        triangle.gradient_per_m[static_cast<std::size_t>(local_node)][0] * phi;
                    potential_gradient[1] +=
                        triangle.gradient_per_m[static_cast<std::size_t>(local_node)][1] * phi;
                }
                for (int row = 0; row < 3; ++row) {
                    const std::size_t spin = static_cast<std::size_t>(
                        triangle.spins[static_cast<std::size_t>(row)]);
                    field_rhs_mode[3u * spin] +=
                        -triangle.ms_a_per_m * triangle.area_m2 / 3.0 *
                        potential_gradient[0];
                    field_rhs_mode[3u * spin + 1u] +=
                        -triangle.ms_a_per_m * triangle.area_m2 / 3.0 *
                        potential_gradient[1];
                    Complex axial_projection{};
                    for (int column = 0; column < 3; ++column) {
                        axial_projection += triangle_mass_entry(
                            triangle.area_m2, static_cast<std::size_t>(row),
                            static_cast<std::size_t>(column)) *
                            potential_node_mode[
                                triangle.nodes[static_cast<std::size_t>(column)]];
                    }
                    field_rhs_mode[3u * spin + 2u] +=
                        Complex(0.0, axial_derivative_rad_per_m * triangle.ms_a_per_m) *
                        axial_projection;
                }
            }
        }

        for (std::size_t component = 0u; component < 3u; ++component) {
            for (std::size_t spin = 0u; spin < spin_count; ++spin) {
                const Complex rhs = field_rhs_mode[3u * spin + component];
                mass_rhs_real[static_cast<int>(spin)] = rhs.real();
                mass_rhs_imag[static_cast<int>(spin)] = rhs.imag();
            }
            if (interrupted()) {
                error = "waveguide FEM Bloch field evaluation interrupted";
                return false;
            }
            if (!magnetic_mass_system->solve(
                    mass_rhs_real, mass_solution_real, mass_residual,
                    "Ms-weighted magnetic mass", error) ||
                !magnetic_mass_system->solve(
                    mass_rhs_imag, mass_solution_imag, mass_residual,
                    "Ms-weighted magnetic mass", error)) {
                return false;
            }
            for (std::size_t spin = 0u; spin < spin_count; ++spin) {
                local_effective_field[3u * spin + component] = Complex(
                    mass_solution_real[static_cast<int>(spin)],
                    mass_solution_imag[static_cast<int>(spin)]);
            }
        }
        return true;
    }

    bool evaluate_bloch_linearized(
        double modulation_q_rad_per_m,
        std::size_t requested_phase_count,
        std::size_t spin_count,
        const double *phase_rad,
        const Complex *delta_magnetization_aos,
        Complex *delta_effective_field_aos,
        char *error_message,
        std::size_t error_capacity) noexcept
    {
        try {
            std::string error;
            if (!prepared) {
                error = "waveguide FEM orbit field must be prepared before evaluation";
                copy_error(error_message, error_capacity, error);
                return false;
            }
            if (spin_count != magnetic_nodes.size() || phase_rad == nullptr ||
                delta_magnetization_aos == nullptr || delta_effective_field_aos == nullptr) {
                error = "waveguide Bloch field batch layout does not match the prepared active magnetic nodes";
                copy_error(error_message, error_capacity, error);
                return false;
            }
            std::size_t phase_spin_count = 0u;
            std::size_t value_count = 0u;
            if (!checked_product(requested_phase_count, spin_count, phase_spin_count) ||
                !checked_product(phase_spin_count, 3u, value_count)) {
                error = "waveguide Bloch field batch shape overflows";
                copy_error(error_message, error_capacity, error);
                return false;
            }
            if (!validate_phase_grid(requested_phase_count, phase_rad, error) ||
                !ensure_bloch_phase_workspace(
                    requested_phase_count, modulation_q_rad_per_m, error)) {
                copy_error(error_message, error_capacity, error);
                return false;
            }
            for (std::size_t index = 0u; index < value_count; ++index) {
                if (!std::isfinite(delta_magnetization_aos[index].real()) ||
                    !std::isfinite(delta_magnetization_aos[index].imag())) {
                    error = "waveguide Bloch perturbation contains a non-finite value";
                    copy_error(error_message, error_capacity, error);
                    return false;
                }
            }
            if (interrupted()) {
                error = "waveguide FEM Bloch field evaluation interrupted";
                copy_error(error_message, error_capacity, error);
                return false;
            }

            const double inverse_phase_count =
                1.0 / static_cast<double>(requested_phase_count);
            const long long half = static_cast<long long>(requested_phase_count / 2u);
            for (std::size_t phase = 0u; phase < requested_phase_count; ++phase) {
                for (std::size_t mode = 0u; mode < bloch_mode_count; ++mode) {
                    const long long harmonic = static_cast<long long>(mode) - half;
                    bloch_phase_twiddle[phase * bloch_mode_count + mode] = std::exp(
                        Complex(0.0, -static_cast<double>(harmonic) * phase_rad[phase]));
                }
            }
            std::fill(bloch_field_modes.begin(), bloch_field_modes.end(), Complex{});
            for (std::size_t mode = 0u; mode < bloch_mode_count; ++mode) {
                if (interrupted()) {
                    error = "waveguide FEM Bloch field evaluation interrupted";
                    copy_error(error_message, error_capacity, error);
                    return false;
                }
                const long long harmonic = static_cast<long long>(mode) - half;
                const double wave_number = modulation_q_rad_per_m +
                    static_cast<double>(harmonic) * problem.wave_number_rad_per_m;
                if (!std::isfinite(wave_number)) {
                    error = "waveguide Q+h*k0 sideband is not representable";
                    copy_error(error_message, error_capacity, error);
                    return false;
                }
                std::fill(magnetization_mode.begin(), magnetization_mode.end(), Complex{});
                for (std::size_t spin = 0u; spin < spin_count; ++spin) {
                    for (std::size_t phase = 0u; phase < requested_phase_count; ++phase) {
                        const Complex *global_m = delta_magnetization_aos +
                            3u * (phase * spin_count + spin);
                        const Complex twiddle =
                            bloch_phase_twiddle[phase * bloch_mode_count + mode];
                        for (std::size_t local_axis = 0u; local_axis < 3u; ++local_axis) {
                            Complex local_m{};
                            for (std::size_t global_component = 0u;
                                 global_component < 3u; ++global_component) {
                                local_m += frame_local_to_global[local_axis][global_component] *
                                    global_m[global_component];
                            }
                            magnetization_mode[3u * spin + local_axis] +=
                                inverse_phase_count * twiddle * local_m;
                        }
                    }
                }
                Complex *mode_field = bloch_field_modes.data() +
                    mode * 3u * spin_count;
                SparseSolveSystem *poisson = problem.demag_enabled
                    ? bloch_poisson_bank[mode].get() : nullptr;
                if (!evaluate_linearized_fourier_mode(
                        magnetization_mode.data(), wave_number, wave_number, poisson,
                        effective_field_mode.data(), mode, error)) {
                    copy_error(error_message, error_capacity, error);
                    return false;
                }
                std::copy(effective_field_mode.begin(), effective_field_mode.end(), mode_field);
            }

            for (std::size_t phase = 0u; phase < requested_phase_count; ++phase) {
                for (std::size_t spin = 0u; spin < spin_count; ++spin) {
                    Complex local_h[3]{};
                    for (std::size_t mode = 0u; mode < bloch_mode_count; ++mode) {
                        const long long harmonic = static_cast<long long>(mode) - half;
                        const Complex reconstruction = std::exp(
                            Complex(0.0, static_cast<double>(harmonic) * phase_rad[phase]));
                        const Complex *mode_field = bloch_field_modes.data() +
                            3u * (mode * spin_count + spin);
                        for (std::size_t local_axis = 0u; local_axis < 3u; ++local_axis) {
                            local_h[local_axis] += mode_field[local_axis] * reconstruction;
                        }
                    }
                    Complex *global_h = delta_effective_field_aos +
                        3u * (phase * spin_count + spin);
                    for (std::size_t global_component = 0u;
                         global_component < 3u; ++global_component) {
                        global_h[global_component] = Complex{};
                        for (std::size_t local_axis = 0u; local_axis < 3u; ++local_axis) {
                            global_h[global_component] +=
                                frame_local_to_global[local_axis][global_component] *
                                local_h[local_axis];
                        }
                        if (!std::isfinite(global_h[global_component].real()) ||
                            !std::isfinite(global_h[global_component].imag())) {
                            error = "waveguide FEM Bloch field evaluation produced a non-finite value";
                            copy_error(error_message, error_capacity, error);
                            return false;
                        }
                    }
                }
            }
            if (error_message != nullptr && error_capacity != 0u) {
                error_message[0] = '\0';
            }
            return true;
        } catch (const std::exception &exception) {
            copy_error(error_message, error_capacity, exception.what());
            return false;
        } catch (...) {
            copy_error(error_message, error_capacity,
                       "waveguide Bloch field evaluation failed with an unknown exception");
            return false;
        }
    }

    bool evaluate(
        std::size_t requested_phase_count,
        std::size_t spin_count,
        const double *phase_rad,
        const double *magnetization_aos,
        double *effective_field_aos,
        char *error_message,
        std::size_t error_capacity) noexcept
    {
        try {
            std::string error;
            if (!prepared) {
                error = "waveguide FEM orbit field must be prepared before evaluation";
                copy_error(error_message, error_capacity, error);
                return false;
            }
            if (spin_count != magnetic_nodes.size() || phase_rad == nullptr ||
                magnetization_aos == nullptr || effective_field_aos == nullptr) {
                error = "waveguide field batch layout does not match the prepared active magnetic nodes";
                copy_error(error_message, error_capacity, error);
                return false;
            }
            std::size_t phase_spin_count = 0u;
            std::size_t value_count = 0u;
            if (!checked_product(requested_phase_count, spin_count, phase_spin_count) ||
                !checked_product(phase_spin_count, 3u, value_count)) {
                error = "waveguide field batch shape overflows";
                copy_error(error_message, error_capacity, error);
                return false;
            }
            if (!validate_phase_grid(requested_phase_count, phase_rad, error)) {
                copy_error(error_message, error_capacity, error);
                return false;
            }
            for (std::size_t index = 0u; index < value_count; ++index) {
                if (!std::isfinite(magnetization_aos[index])) {
                    error = "waveguide full-vector magnetization batch must be finite";
                    copy_error(error_message, error_capacity, error);
                    return false;
                }
            }
            if (interrupted()) {
                error = "waveguide FEM orbit field evaluation interrupted";
                copy_error(error_message, error_capacity, error);
                return false;
            }
            if (!ensure_phase_workspace(requested_phase_count, error)) {
                copy_error(error_message, error_capacity, error);
                return false;
            }

            for (std::size_t phase = 0u; phase < phase_count; ++phase) {
                for (std::size_t harmonic = 0u; harmonic < mode_count; ++harmonic) {
                    const double angle = static_cast<double>(harmonic) * phase_rad[phase];
                    phase_twiddle[phase * mode_count + harmonic] =
                        Complex(std::cos(angle), -std::sin(angle));
                }
            }

            std::fill(local_field_aos.begin(), local_field_aos.end(), 0.0);
            for (std::size_t phase = 0u; phase < phase_count; ++phase) {
                for (std::size_t spin = 0u; spin < spin_count; ++spin) {
                    for (std::size_t component = 0u; component < 3u; ++component) {
                        local_field_aos[(phase * spin_count + spin) * 3u + component] =
                            bias_local_a_per_m[3u * spin + component];
                    }
                }
            }

            const double inverse_phase_count =
                1.0 / static_cast<double>(phase_count);
            const bool has_nyquist = phase_count % 2u == 0u && phase_count > 1u;
            for (std::size_t harmonic = 0u; harmonic < mode_count; ++harmonic) {
                if (interrupted()) {
                    error = "waveguide FEM orbit field evaluation interrupted";
                    copy_error(error_message, error_capacity, error);
                    return false;
                }
                const bool nyquist = has_nyquist && harmonic == phase_count / 2u;
                const double h = static_cast<double>(harmonic);
                const double hk = harmonic == 0u ? 0.0 : h * problem.wave_number_rad_per_m;
                const double first_derivative_hk = nyquist ? 0.0 : hk;
                const double hk_squared = hk * hk;
                if (!std::isfinite(hk) || !std::isfinite(hk_squared)) {
                    error = "waveguide h*k coefficient is not representable";
                    copy_error(error_message, error_capacity, error);
                    return false;
                }

                std::fill(magnetization_mode.begin(), magnetization_mode.end(), Complex{});
                for (std::size_t spin = 0u; spin < spin_count; ++spin) {
                    for (std::size_t phase = 0u; phase < phase_count; ++phase) {
                        const double *global_m = magnetization_aos +
                            3u * (phase * spin_count + spin);
                        const Complex twiddle =
                            phase_twiddle[phase * mode_count + harmonic];
                        for (std::size_t local_axis = 0u; local_axis < 3u; ++local_axis) {
                            const double local_m = global_m[0] *
                                    frame_local_to_global[local_axis][0] +
                                global_m[1] * frame_local_to_global[local_axis][1] +
                                global_m[2] * frame_local_to_global[local_axis][2];
                            magnetization_mode[3u * spin + local_axis] +=
                                inverse_phase_count * twiddle * local_m;
                        }
                    }
                }
                SparseSolveSystem *poisson = problem.demag_enabled
                    ? poisson_bank[harmonic].get() : nullptr;
                if (!evaluate_linearized_fourier_mode(
                        magnetization_mode.data(), hk, first_derivative_hk, poisson,
                        effective_field_mode.data(), harmonic, error)) {
                    copy_error(error_message, error_capacity, error);
                    return false;
                }

                for (std::size_t phase = 0u; phase < phase_count; ++phase) {
                    const double angle = h * phase_rad[phase];
                    const Complex reconstruction(std::cos(angle), std::sin(angle));
                    const double multiplicity =
                        harmonic == 0u || nyquist ? 1.0 : 2.0;
                    for (std::size_t spin = 0u; spin < spin_count; ++spin) {
                        for (std::size_t component = 0u; component < 3u; ++component) {
                            const Complex contribution =
                                effective_field_mode[3u * spin + component] * reconstruction;
                            local_field_aos[
                                3u * (phase * spin_count + spin) + component] +=
                                multiplicity * contribution.real();
                        }
                    }
                }
            }

            for (std::size_t phase = 0u; phase < phase_count; ++phase) {
                for (std::size_t spin = 0u; spin < spin_count; ++spin) {
                    const double *local_h = local_field_aos.data() +
                        3u * (phase * spin_count + spin);
                    double *global_h = effective_field_aos +
                        3u * (phase * spin_count + spin);
                    for (std::size_t global_component = 0u;
                         global_component < 3u;
                         ++global_component) {
                        global_h[global_component] = 0.0;
                        for (std::size_t local_axis = 0u; local_axis < 3u; ++local_axis) {
                            global_h[global_component] +=
                                frame_local_to_global[local_axis][global_component] *
                                local_h[local_axis];
                        }
                        if (!std::isfinite(global_h[global_component])) {
                            error = "waveguide FEM field evaluation produced a non-finite field";
                            copy_error(error_message, error_capacity, error);
                            return false;
                        }
                    }
                }
            }
            if (error_message != nullptr && error_capacity != 0u) {
                error_message[0] = '\0';
            }
            return true;
        } catch (const std::exception &exception) {
            copy_error(error_message, error_capacity, exception.what());
            return false;
        } catch (...) {
            copy_error(error_message, error_capacity,
                       "waveguide FEM field evaluation failed with an unknown exception");
            return false;
        }
    }
#else
    bool assemble_sparse_operators(std::string &error)
    {
        error = "waveguide orbit field requires the native MFEM stack";
        return false;
    }

    bool ensure_phase_workspace(std::size_t, std::string &error)
    {
        error = "waveguide orbit field requires the native MFEM stack";
        return false;
    }

    bool evaluate(
        std::size_t,
        std::size_t,
        const double *,
        const double *,
        double *,
        char *error_message,
        std::size_t error_capacity) noexcept
    {
        copy_error(error_message, error_capacity,
                   "waveguide orbit field requires the native MFEM stack");
        return false;
    }

    bool evaluate_bloch_linearized(
        double,
        std::size_t,
        std::size_t,
        const double *,
        const Complex *,
        Complex *,
        char *error_message,
        std::size_t error_capacity) noexcept
    {
        copy_error(error_message, error_capacity,
                   "waveguide Bloch field requires the native MFEM stack");
        return false;
    }
#endif
};

WaveguideOrbitField::WaveguideOrbitField(const WaveguideOrbitFieldProblem &problem)
    : impl_(std::make_unique<Impl>(problem))
{
}

WaveguideOrbitField::~WaveguideOrbitField() = default;

bool WaveguideOrbitField::prepare(std::string &error)
{
    error.clear();
#if FULLMAG_HAS_MFEM_STACK
    static_assert(std::is_same_v<mfem::real_t, double>,
                  "WaveguideOrbitField requires the MFEM FP64 scalar build");
    try {
        impl_->prepared = false;
#if FULLMAG_HAS_MFEM_STACK
        impl_->phase_count = 0u;
        impl_->mode_count = 0u;
        impl_->bloch_phase_count = 0u;
        impl_->bloch_mode_count = 0u;
        impl_->bloch_poisson_bank.clear();
        impl_->bloch_phase_twiddle.clear();
        impl_->bloch_field_modes.clear();
        impl_->poisson_bank.clear();
        impl_->magnetic_mass_system.reset();
        impl_->exchange_stiffness.reset();
        impl_->exchange_mass.reset();
        impl_->phase_twiddle.clear();
        impl_->magnetization_mode.clear();
        impl_->field_rhs_mode.clear();
        impl_->effective_field_mode.clear();
        impl_->potential_rhs_mode.clear();
        impl_->potential_node_mode.clear();
        impl_->local_field_aos.clear();
#endif
        impl_->nodes_uv_m.clear();
        impl_->triangles.clear();
        impl_->magnetic_nodes.clear();
        impl_->node_to_spin.clear();
        impl_->spin_action_j_s_per_m.clear();
        impl_->bias_local_a_per_m.clear();
        impl_->potential_dof_by_node.clear();
        impl_->free_potential_dof_count = 0u;
        if (!impl_->validate_and_build_geometry(error)) {
            return false;
        }
        return true;
    } catch (const std::exception &exception) {
        error = exception.what();
        return false;
    } catch (...) {
        error = "waveguide orbit field preparation failed with an unknown exception";
        return false;
    }
#else
    error = "waveguide orbit field requires the native MFEM stack";
    return false;
#endif
}

const std::vector<std::uint32_t> &WaveguideOrbitField::magnetic_nodes() const noexcept
{
    return impl_->magnetic_nodes;
}

const std::vector<double> &
WaveguideOrbitField::spin_action_per_length_j_s_per_m() const noexcept
{
    return impl_->spin_action_j_s_per_m;
}

bool WaveguideOrbitField::evaluate_batch(
    std::size_t phase_count,
    std::size_t spin_count,
    const double *phase_rad,
    const double *magnetization_aos,
    double *effective_field_aos,
    char *error_message,
    std::size_t error_capacity) noexcept
{
    return impl_->evaluate(
        phase_count, spin_count, phase_rad, magnetization_aos,
        effective_field_aos, error_message, error_capacity);
}

bool WaveguideOrbitField::evaluate_bloch_linearized_batch(
    double modulation_q_rad_per_m,
    std::size_t phase_count,
    std::size_t spin_count,
    const double *phase_rad,
    const std::complex<double> *delta_magnetization_aos,
    std::complex<double> *delta_effective_field_aos,
    char *error_message,
    std::size_t error_capacity) noexcept
{
    return impl_->evaluate_bloch_linearized(
        modulation_q_rad_per_m, phase_count, spin_count, phase_rad,
        delta_magnetization_aos, delta_effective_field_aos,
        error_message, error_capacity);
}

bool WaveguideOrbitField::evaluate_bloch_callback(
    void *user_context,
    double modulation_q_rad_per_m,
    std::size_t phase_count,
    std::size_t spin_count,
    const double *phase_rad,
    const std::complex<double> *delta_magnetization_aos,
    std::complex<double> *delta_effective_field_aos,
    char *error_message,
    std::size_t error_capacity) noexcept
{
    if (user_context == nullptr) {
        copy_error(error_message, error_capacity,
                   "waveguide Bloch field callback received a null user context");
        return false;
    }
    return static_cast<WaveguideOrbitField *>(user_context)->evaluate_bloch_linearized_batch(
        modulation_q_rad_per_m, phase_count, spin_count, phase_rad,
        delta_magnetization_aos, delta_effective_field_aos,
        error_message, error_capacity);
}

bool WaveguideOrbitField::evaluate_callback(
    void *user_context,
    std::size_t phase_count,
    std::size_t spin_count,
    const double *phase_rad,
    const double *magnetization_aos,
    double *effective_field_aos,
    char *error_message,
    std::size_t error_capacity) noexcept
{
    if (user_context == nullptr) {
        copy_error(error_message, error_capacity,
                   "waveguide orbit field callback received a null user context");
        return false;
    }
    return static_cast<WaveguideOrbitField *>(user_context)->evaluate_batch(
        phase_count, spin_count, phase_rad, magnetization_aos,
        effective_field_aos, error_message, error_capacity);
}

fd::ConservativeOrbitFieldCallback WaveguideOrbitField::callback() noexcept
{
    return fd::ConservativeOrbitFieldCallback{
        this, &WaveguideOrbitField::evaluate_callback};
}

} // namespace fullmag::fem::nonlinear
