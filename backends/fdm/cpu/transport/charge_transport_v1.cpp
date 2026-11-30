#include <fullmag/fdm/cpu/charge_transport_v1.hpp>

#include <algorithm>
#include <atomic>
#include <cmath>
#include <limits>
#include <new>
#include <numeric>
#include <queue>
#include <stdexcept>
#include <utility>

namespace fullmag::fdm::cpu::transport::v1 {

BoundaryCondition BoundaryCondition::insulating() noexcept {
    return {BoundaryKind::insulating, 0.0};
}

BoundaryCondition BoundaryCondition::voltage(double potential_v) noexcept {
    return {BoundaryKind::voltage_electrode, potential_v};
}

BoundaryCondition BoundaryCondition::total_current(double outward_current_a) noexcept {
    return {BoundaryKind::total_current_electrode, outward_current_a};
}

BoundaryCondition BoundaryCondition::specified_outward_current_density() noexcept {
    return {BoundaryKind::specified_outward_current_density, 0.0};
}

BoundaryCondition &BoundaryConditions::operator[](Face face) noexcept {
    return values[static_cast<std::size_t>(face)];
}

const BoundaryCondition &BoundaryConditions::operator[](Face face) const noexcept {
    return values[static_cast<std::size_t>(face)];
}

OrientedMixingInterface OrientedMixingInterface::one_way(
    StructuredFace face,
    std::size_t from_cell,
    std::size_t to_cell,
    double g_up_s_per_m2,
    double g_down_s_per_m2) noexcept {
    return {face, from_cell, to_cell, g_up_s_per_m2, g_down_s_per_m2};
}

AcceptedChargeSnapshot::AcceptedChargeSnapshot(
    std::uint64_t identity,
    Grid grid,
    std::vector<double> conductivity_s_per_m,
    std::vector<std::uint8_t> active_cells,
    std::vector<double> potential_v,
    FaceCurrentDensity face_current_density_a_per_m2,
    std::vector<OrientedMixingInterface> interfaces,
    std::vector<ImpressedPotentialJumpFace> impressed_potential_jump_faces,
    std::vector<ChargeInterfaceFluxObservation> interface_fluxes)
    : identity_(identity),
      grid_(grid),
      conductivity_s_per_m_(std::move(conductivity_s_per_m)),
      active_cells_(std::move(active_cells)),
      potential_v_(std::move(potential_v)),
      face_current_density_a_per_m2_(std::move(face_current_density_a_per_m2)),
      interfaces_(std::move(interfaces)),
      impressed_potential_jump_faces_(std::move(impressed_potential_jump_faces)),
      interface_fluxes_(std::move(interface_fluxes)) {}

namespace {

constexpr std::size_t no_component = std::numeric_limits<std::size_t>::max();

struct DomainAnalysis {
    std::vector<std::uint8_t> conducting;
    std::vector<std::size_t> conducting_cells;
    std::vector<std::size_t> component_of_cell;
    std::vector<std::vector<std::size_t>> component_cells;
    std::vector<std::uint8_t> component_anchored;
    std::array<std::vector<std::size_t>, 6> boundary_cells;
    std::array<BoundaryCondition, 6> boundary;
    std::array<std::size_t, 3> face_counts{};
    std::array<std::vector<const OrientedMixingInterface *>, 3> interface_by_face;
    std::array<std::vector<const ImpressedPotentialJumpFace *>, 3>
        potential_jump_by_face;
    std::array<std::vector<const SpecifiedOutwardCurrentDensityFace *>, 3>
        outward_density_by_face;
    std::array<std::size_t, 6> outward_density_count_by_boundary{};
};

struct CellNeighbors {
    std::array<std::size_t, 6> cells{};
    std::array<std::size_t, 6> axis{};
    std::array<std::size_t, 6> face_index{};
    std::size_t count = 0;
};

struct InternalChargeEdge {
    std::size_t lower = 0;
    std::size_t upper = 0;
    double weight = 0.0;
    double sigma_or_inv_r = 0.0;
    double spacing = 1.0;
    bool direct_weight_finite = true;
    bool is_mixing = false;
};

struct VoltageElectrodeTerm {
    std::size_t cell = 0;
    double conductivity = 0.0;
    double half_spacing = 0.0;
    double spacing = 1.0;
};

struct TotalCurrentElectrodeTerm {
    double inv_conductance_sum = 0.0;
    double half_spacing = 0.0;
    double spacing = 1.0;
    std::vector<std::size_t> cells;
    std::vector<double> conductivities;
    std::vector<double> cell_conductances;
};

struct LinearChargeOperator {
    std::vector<InternalChargeEdge> internal_edges;
    std::vector<VoltageElectrodeTerm> voltage_terms;
    std::vector<TotalCurrentElectrodeTerm> total_current_terms;
    std::vector<double> inv_diag;
};

struct OperatorWorkspace {
    FaceCurrentDensity fluxes;
    std::vector<double> divergence;
};

SolveResult failure(Status status, std::string message) {
    SolveResult result;
    result.status = status;
    result.message = std::move(message);
    return result;
}

bool checked_multiply(std::size_t left, std::size_t right, std::size_t &result) {
    if (left != 0 && right > std::numeric_limits<std::size_t>::max() / left) {
        return false;
    }
    result = left * right;
    return true;
}

bool checked_add(std::size_t left, std::size_t right, std::size_t &result) {
    if (right > std::numeric_limits<std::size_t>::max() - left) {
        return false;
    }
    result = left + right;
    return true;
}

bool face_counts(const Grid &grid, std::array<std::size_t, 3> &counts) {
    std::size_t nx_faces = 0;
    std::size_t ny_faces = 0;
    std::size_t nz_faces = 0;
    std::size_t scratch = 0;
    if (!checked_add(grid.nx, 1, nx_faces) ||
        !checked_multiply(nx_faces, grid.ny, scratch) ||
        !checked_multiply(scratch, grid.nz, counts[0]) ||
        !checked_add(grid.ny, 1, ny_faces) ||
        !checked_multiply(grid.nx, ny_faces, scratch) ||
        !checked_multiply(scratch, grid.nz, counts[1]) ||
        !checked_add(grid.nz, 1, nz_faces) ||
        !checked_multiply(grid.nx, grid.ny, scratch) ||
        !checked_multiply(scratch, nz_faces, counts[2])) {
        return false;
    }
    return true;
}

bool cell_count(const Grid &grid, std::size_t &count) {
    std::size_t xy = 0;
    return checked_multiply(grid.nx, grid.ny, xy) && checked_multiply(xy, grid.nz, count);
}

std::size_t cell_index(const Grid &grid, std::size_t x, std::size_t y, std::size_t z) {
    return x + grid.nx * (y + grid.ny * z);
}

bool structured_face_index(const Grid &grid,
                           const StructuredFace &face,
                           std::size_t &result) {
    std::size_t count = 0;
    if (!cell_count(grid, count) || face.axis > 2 ||
        face.negative_cell >= count || face.positive_cell >= count) {
        return false;
    }
    const auto coordinates = [&grid](std::size_t cell) {
        const std::size_t x = cell % grid.nx;
        const std::size_t yz = cell / grid.nx;
        return std::array<std::size_t, 3>{x, yz % grid.ny, yz / grid.ny};
    };
    const auto negative = coordinates(face.negative_cell);
    const auto positive = coordinates(face.positive_cell);
    for (std::size_t axis = 0; axis < 3; ++axis) {
        if (axis == face.axis) {
            if (negative[axis] + 1 != positive[axis]) {
                return false;
            }
        } else if (negative[axis] != positive[axis]) {
            return false;
        }
    }
    if (face.axis == 0) {
        result = positive[0] + (grid.nx + 1) *
                                   (negative[1] + grid.ny * negative[2]);
    } else if (face.axis == 1) {
        result = negative[0] + grid.nx *
                                  (positive[1] + (grid.ny + 1) * negative[2]);
    } else {
        result = negative[0] + grid.nx *
                                  (negative[1] + grid.ny * positive[2]);
    }
    return true;
}

bool is_min_face(Face face) {
    return face == Face::x_min || face == Face::y_min || face == Face::z_min;
}

double face_area(const Grid &grid, Face face);

Face external_face_side(std::size_t axis, std::int32_t outward_normal_sign) {
    if (axis == 0) {
        return outward_normal_sign < 0 ? Face::x_min : Face::x_max;
    }
    if (axis == 1) {
        return outward_normal_sign < 0 ? Face::y_min : Face::y_max;
    }
    return outward_normal_sign < 0 ? Face::z_min : Face::z_max;
}

bool validate_external_face(const Grid &grid,
                            const StructuredExternalFace &face,
                            Face &side) {
    std::size_t count = 0;
    if (!cell_count(grid, count) || face.axis > 2 || face.adjacent_cell >= count ||
        (face.outward_normal_sign != -1 && face.outward_normal_sign != 1)) {
        return false;
    }
    const std::size_t x = face.adjacent_cell % grid.nx;
    const std::size_t yz = face.adjacent_cell / grid.nx;
    const std::size_t y = yz % grid.ny;
    const std::size_t z = yz / grid.ny;
    const std::array<std::size_t, 3> coordinate{x, y, z};
    const std::array<std::size_t, 3> extent{grid.nx, grid.ny, grid.nz};
    const bool on_expected_side = face.outward_normal_sign < 0
                                      ? coordinate[face.axis] == 0
                                      : coordinate[face.axis] + 1 == extent[face.axis];
    if (!on_expected_side) {
        return false;
    }
    std::size_t expected_index = 0;
    if (face.axis == 0) {
        const std::size_t fx = face.outward_normal_sign < 0 ? 0 : grid.nx;
        expected_index = fx + (grid.nx + 1) * (y + grid.ny * z);
    } else if (face.axis == 1) {
        const std::size_t fy = face.outward_normal_sign < 0 ? 0 : grid.ny;
        expected_index = x + grid.nx * (fy + (grid.ny + 1) * z);
    } else {
        const std::size_t fz = face.outward_normal_sign < 0 ? 0 : grid.nz;
        expected_index = x + grid.nx * (y + grid.ny * fz);
    }
    side = external_face_side(face.axis, face.outward_normal_sign);
    return face.face_index == expected_index && face.area_m2 == face_area(grid, side);
}

double face_spacing(const Grid &grid, Face face) {
    if (face == Face::x_min || face == Face::x_max) {
        return grid.dx_m;
    }
    if (face == Face::y_min || face == Face::y_max) {
        return grid.dy_m;
    }
    return grid.dz_m;
}

double face_area(const Grid &grid, Face face) {
    if (face == Face::x_min || face == Face::x_max) {
        return grid.dy_m * grid.dz_m;
    }
    if (face == Face::y_min || face == Face::y_max) {
        return grid.dx_m * grid.dz_m;
    }
    return grid.dx_m * grid.dy_m;
}

CellNeighbors neighboring_cells(const Grid &grid, std::size_t cell) {
    const std::size_t x = cell % grid.nx;
    const std::size_t yz = cell / grid.nx;
    const std::size_t y = yz % grid.ny;
    const std::size_t z = yz / grid.ny;
    const std::size_t xy = grid.nx * grid.ny;
    CellNeighbors neighbors;
    if (x > 0) {
        const std::size_t idx = neighbors.count++;
        neighbors.cells[idx] = cell - 1;
        neighbors.axis[idx] = 0;
        neighbors.face_index[idx] = x + (grid.nx + 1) * (y + grid.ny * z);
    }
    if (x + 1 < grid.nx) {
        const std::size_t idx = neighbors.count++;
        neighbors.cells[idx] = cell + 1;
        neighbors.axis[idx] = 0;
        neighbors.face_index[idx] = (x + 1) + (grid.nx + 1) * (y + grid.ny * z);
    }
    if (y > 0) {
        const std::size_t idx = neighbors.count++;
        neighbors.cells[idx] = cell - grid.nx;
        neighbors.axis[idx] = 1;
        neighbors.face_index[idx] = x + grid.nx * (y + (grid.ny + 1) * z);
    }
    if (y + 1 < grid.ny) {
        const std::size_t idx = neighbors.count++;
        neighbors.cells[idx] = cell + grid.nx;
        neighbors.axis[idx] = 1;
        neighbors.face_index[idx] = x + grid.nx * ((y + 1) + (grid.ny + 1) * z);
    }
    if (z > 0) {
        const std::size_t idx = neighbors.count++;
        neighbors.cells[idx] = cell - xy;
        neighbors.axis[idx] = 2;
        neighbors.face_index[idx] = x + grid.nx * (y + grid.ny * z);
    }
    if (z + 1 < grid.nz) {
        const std::size_t idx = neighbors.count++;
        neighbors.cells[idx] = cell + xy;
        neighbors.axis[idx] = 2;
        neighbors.face_index[idx] = x + grid.nx * (y + grid.ny * (z + 1));
    }
    return neighbors;
}

void populate_boundary_cells(const Problem &problem, DomainAnalysis &analysis) {
    const auto &grid = problem.grid;
    for (std::size_t z = 0; z < grid.nz; ++z) {
        for (std::size_t y = 0; y < grid.ny; ++y) {
            analysis.boundary_cells[static_cast<std::size_t>(Face::x_min)].push_back(
                cell_index(grid, 0, y, z));
            analysis.boundary_cells[static_cast<std::size_t>(Face::x_max)].push_back(
                cell_index(grid, grid.nx - 1, y, z));
        }
    }
    for (std::size_t z = 0; z < grid.nz; ++z) {
        for (std::size_t x = 0; x < grid.nx; ++x) {
            analysis.boundary_cells[static_cast<std::size_t>(Face::y_min)].push_back(
                cell_index(grid, x, 0, z));
            analysis.boundary_cells[static_cast<std::size_t>(Face::y_max)].push_back(
                cell_index(grid, x, grid.ny - 1, z));
        }
    }
    for (std::size_t y = 0; y < grid.ny; ++y) {
        for (std::size_t x = 0; x < grid.nx; ++x) {
            analysis.boundary_cells[static_cast<std::size_t>(Face::z_min)].push_back(
                cell_index(grid, x, y, 0));
            analysis.boundary_cells[static_cast<std::size_t>(Face::z_max)].push_back(
                cell_index(grid, x, y, grid.nz - 1));
        }
    }
}

SolveResult analyze_problem(const Problem &problem,
                            const SolverOptions &options,
                            DomainAnalysis &analysis) {
    const auto &grid = problem.grid;
    if (grid.nx == 0 || grid.ny == 0 || grid.nz == 0 ||
        !std::isfinite(grid.dx_m) || !std::isfinite(grid.dy_m) ||
        !std::isfinite(grid.dz_m) || grid.dx_m <= 0.0 || grid.dy_m <= 0.0 ||
        grid.dz_m <= 0.0) {
        return failure(Status::invalid_argument,
                       "charge grid counts and cell dimensions must be positive and finite");
    }
    const double cell_volume_m3 = grid.dx_m * grid.dy_m * grid.dz_m;
    if (!std::isfinite(cell_volume_m3) || cell_volume_m3 <= 0.0 ||
        !std::isfinite(grid.dx_m * grid.dy_m) ||
        !std::isfinite(grid.dx_m * grid.dz_m) ||
        !std::isfinite(grid.dy_m * grid.dz_m)) {
        return failure(Status::invalid_argument,
                       "charge cell volume and face areas must be positive and finite");
    }
    std::size_t count = 0;
    if (!cell_count(grid, count)) {
        return failure(Status::invalid_argument, "charge grid cell count overflows size_t");
    }
    if (!face_counts(grid, analysis.face_counts)) {
        return failure(Status::invalid_argument, "charge grid face count overflows size_t");
    }
    for (std::size_t axis = 0; axis < 3; ++axis) {
        analysis.interface_by_face[axis].assign(analysis.face_counts[axis], nullptr);
        analysis.potential_jump_by_face[axis].assign(analysis.face_counts[axis], nullptr);
        analysis.outward_density_by_face[axis].assign(analysis.face_counts[axis], nullptr);
    }
    if (problem.conductivity_s_per_m.size() != count ||
        problem.active_cells.size() != count) {
        return failure(Status::invalid_argument,
                       "charge conductivity and active mask must contain one value per cell");
    }
    if (!std::isfinite(options.relative_tolerance) || options.relative_tolerance <= 0.0 ||
        !std::isfinite(options.absolute_tolerance_a_per_m3) ||
        options.absolute_tolerance_a_per_m3 < 0.0 || options.max_iterations == 0) {
        return failure(Status::invalid_argument,
                       "charge relative tolerance must be finite and positive; absolute tolerance must be finite and non-negative; max_iterations must be positive");
    }

    analysis.conducting.assign(count, 0);
    analysis.conducting_cells.clear();
    analysis.conducting_cells.reserve(count);
    for (std::size_t cell = 0; cell < count; ++cell) {
        const double conductivity = problem.conductivity_s_per_m[cell];
        if (!std::isfinite(conductivity) || conductivity < 0.0) {
            return failure(Status::invalid_argument,
                           "charge conductivity must be finite and non-negative");
        }
        const bool is_conducting = problem.active_cells[cell] != 0 && conductivity > 0.0;
        analysis.conducting[cell] = static_cast<std::uint8_t>(is_conducting);
        if (is_conducting) {
            analysis.conducting_cells.push_back(cell);
        }
    }
    if (analysis.conducting_cells.empty()) {
        return failure(Status::invalid_argument,
                       "charge transport requires at least one active conducting cell");
    }

    for (const auto &interface : problem.interfaces) {
        std::size_t face = 0;
        if (!structured_face_index(grid, interface.face, face) ||
            (interface.from_cell != interface.face.negative_cell &&
             interface.from_cell != interface.face.positive_cell) ||
            (interface.to_cell != interface.face.negative_cell &&
             interface.to_cell != interface.face.positive_cell) ||
            interface.from_cell == interface.to_cell) {
            return failure(Status::invalid_argument,
                           "charge mixing interface must name one adjacent oriented internal face and opposite from/to cells");
        }
        if (!analysis.conducting[interface.face.negative_cell] ||
            !analysis.conducting[interface.face.positive_cell]) {
            return failure(Status::invalid_argument,
                           "charge mixing interface requires two active conducting cells");
        }
        const double interface_conductance =
            interface.g_up_s_per_m2 + interface.g_down_s_per_m2;
        if (!std::isfinite(interface.g_up_s_per_m2) ||
            !std::isfinite(interface.g_down_s_per_m2) ||
            interface.g_up_s_per_m2 < 0.0 || interface.g_down_s_per_m2 < 0.0 ||
            !std::isfinite(interface_conductance)) {
            return failure(Status::invalid_argument,
                           "charge mixing G_up/G_down must be finite, non-negative, and have a finite sum");
        }
        auto &owner = analysis.interface_by_face[interface.face.axis][face];
        if (owner != nullptr) {
            return failure(Status::invalid_argument,
                           "a charge face may have only one oriented mixing-interface owner");
        }
        owner = &interface;
    }

    std::size_t source_cut_count = 0;
    for (const auto &jump : problem.impressed_potential_jump_faces) {
        std::size_t face = 0;
        if (!structured_face_index(grid, jump.face, face) ||
            (jump.normal_sign != -1 && jump.normal_sign != 1) ||
            !std::isfinite(jump.potential_jump_v)) {
            return failure(Status::invalid_argument,
                           "impressed potential jump requires one exact internal face, an axis-oriented signed normal, and a finite voltage");
        }
        if (!analysis.conducting[jump.face.negative_cell] ||
            !analysis.conducting[jump.face.positive_cell]) {
            return failure(Status::invalid_argument,
                           "impressed potential jump requires two active conducting cells");
        }
        if (analysis.interface_by_face[jump.face.axis][face] != nullptr) {
            return failure(Status::invalid_argument,
                           "an impressed potential jump may not overlap a mixing interface");
        }
        auto &owner = analysis.potential_jump_by_face[jump.face.axis][face];
        if (owner != nullptr) {
            return failure(Status::invalid_argument,
                           "an internal charge face may belong to only one impressed potential jump");
        }
        owner = &jump;
        source_cut_count = std::max(source_cut_count, jump.source_cut_index + 1);
    }
    if (source_cut_count != 0) {
        std::vector<std::uint8_t> cut_seen(source_cut_count, 0);
        for (const auto &jump : problem.impressed_potential_jump_faces) {
            cut_seen[jump.source_cut_index] = 1;
        }
        if (std::any_of(cut_seen.begin(), cut_seen.end(),
                        [](std::uint8_t seen) { return seen == 0; })) {
            return failure(Status::invalid_argument,
                           "impressed potential jump source_cut_index values must be dense from zero");
        }
    }

    const bool any_unset = std::any_of(problem.boundary.values.begin(),
                                       problem.boundary.values.end(),
                                       [](const BoundaryCondition &condition) {
                                           return condition.kind == BoundaryKind::unset;
                                       });
    if (any_unset) {
        return failure(Status::invalid_argument,
                       "FDM charge requires explicit coverage of all six boundary faces; no natural insulating default is inserted");
    }
    for (std::size_t face = 0; face < analysis.boundary.size(); ++face) {
        analysis.boundary[face] = problem.boundary.values[face];
    }
    for (const auto &condition : analysis.boundary) {
        if (!std::isfinite(condition.value)) {
            return failure(Status::invalid_argument, "charge boundary values must be finite");
        }
        if (condition.kind != BoundaryKind::insulating &&
            condition.kind != BoundaryKind::voltage_electrode &&
            condition.kind != BoundaryKind::total_current_electrode &&
            condition.kind != BoundaryKind::specified_outward_current_density) {
            return failure(Status::invalid_argument, "unknown charge boundary kind");
        }
    }
    for (const auto &specified : problem.specified_outward_current_density_faces) {
        Face side = Face::x_min;
        if (!std::isfinite(specified.outward_current_density_a_per_m2) ||
            !std::isfinite(specified.face.area_m2) || specified.face.area_m2 <= 0.0 ||
            !validate_external_face(grid, specified.face, side)) {
            return failure(Status::invalid_argument,
                           "specified outward current density requires one exact external face with canonical index, adjacent cell, outward sign, and area");
        }
        if (analysis.boundary[static_cast<std::size_t>(side)].kind !=
            BoundaryKind::specified_outward_current_density) {
            return failure(Status::invalid_argument,
                           "specified outward current density conflicts with the owning boundary condition");
        }
        if (!analysis.conducting[specified.face.adjacent_cell]) {
            return failure(Status::invalid_argument,
                           "specified outward current density requires an active conducting adjacent cell");
        }
        auto &slot = analysis.outward_density_by_face[specified.face.axis]
                                                    [specified.face.face_index];
        if (slot != nullptr) {
            return failure(Status::invalid_argument,
                           "specified outward current density contains a duplicate external face");
        }
        slot = &specified;
        ++analysis.outward_density_count_by_boundary[static_cast<std::size_t>(side)];
    }
    for (std::size_t side = 0; side < analysis.boundary.size(); ++side) {
        const bool expects_density = analysis.boundary[side].kind ==
                                     BoundaryKind::specified_outward_current_density;
        if (expects_density != (analysis.outward_density_count_by_boundary[side] != 0)) {
            return failure(Status::invalid_argument,
                           "specified outward current density boundary requires a non-empty exact-face scope and no unowned density records");
        }
    }

    analysis.component_of_cell.assign(count, no_component);
    for (std::size_t seed : analysis.conducting_cells) {
        if (analysis.component_of_cell[seed] != no_component) {
            continue;
        }
        const std::size_t component = analysis.component_cells.size();
        analysis.component_cells.emplace_back();
        std::queue<std::size_t> queue;
        queue.push(seed);
        analysis.component_of_cell[seed] = component;
        while (!queue.empty()) {
            const std::size_t cell = queue.front();
            queue.pop();
            analysis.component_cells.back().push_back(cell);
            const auto neighbors = neighboring_cells(grid, cell);
            for (std::size_t idx = 0; idx < neighbors.count; ++idx) {
                const std::size_t neighbor = neighbors.cells[idx];
                const auto *interface =
                    analysis.interface_by_face[neighbors.axis[idx]][neighbors.face_index[idx]];
                const bool charge_connected =
                    interface == nullptr ||
                    interface->g_up_s_per_m2 + interface->g_down_s_per_m2 > 0.0;
                if (charge_connected && analysis.conducting[neighbor] &&
                    analysis.component_of_cell[neighbor] == no_component) {
                    analysis.component_of_cell[neighbor] = component;
                    queue.push(neighbor);
                }
            }
        }
    }
    analysis.component_anchored.assign(analysis.component_cells.size(), 0);

    if (source_cut_count != 0) {
        std::vector<std::size_t> cut_component(source_cut_count, no_component);
        std::vector<std::size_t> component_cut(analysis.component_cells.size(), no_component);
        for (const auto &jump : problem.impressed_potential_jump_faces) {
            const std::size_t component =
                analysis.component_of_cell[jump.face.negative_cell];
            if (component != analysis.component_of_cell[jump.face.positive_cell]) {
                return failure(Status::invalid_argument,
                               "one impressed potential jump face spans disconnected conductor components");
            }
            auto &owned_component = cut_component[jump.source_cut_index];
            if (owned_component == no_component) {
                owned_component = component;
            } else if (owned_component != component) {
                return failure(Status::invalid_argument,
                               "one impressed potential jump source cut spans multiple conductor components");
            }
            auto &owned_cut = component_cut[component];
            if (owned_cut == no_component) {
                owned_cut = jump.source_cut_index;
            } else if (owned_cut != jump.source_cut_index) {
                return failure(Status::invalid_argument,
                               "one driven conductor component may contain exactly one impressed potential jump source cut");
            }
        }
        std::vector<std::uint8_t> visited(count, 0);
        for (const auto &jump : problem.impressed_potential_jump_faces) {
            std::fill(visited.begin(), visited.end(), 0);
            std::queue<std::size_t> queue;
            queue.push(jump.face.negative_cell);
            visited[jump.face.negative_cell] = 1;
            while (!queue.empty()) {
                const std::size_t cell = queue.front();
                queue.pop();
                const auto neighbors = neighboring_cells(grid, cell);
                for (std::size_t idx = 0; idx < neighbors.count; ++idx) {
                    const std::size_t neighbor = neighbors.cells[idx];
                    const std::size_t axis = neighbors.axis[idx];
                    const std::size_t face = neighbors.face_index[idx];
                    if (analysis.potential_jump_by_face[axis][face] != nullptr ||
                        !analysis.conducting[neighbor] || visited[neighbor]) {
                        continue;
                    }
                    const auto *interface = analysis.interface_by_face[axis][face];
                    if (interface != nullptr &&
                        interface->g_up_s_per_m2 + interface->g_down_s_per_m2 == 0.0) {
                        continue;
                    }
                    visited[neighbor] = 1;
                    queue.push(neighbor);
                }
            }
            if (!visited[jump.face.positive_cell]) {
                return failure(Status::invalid_argument,
                               "impressed potential jump source cut has no connected return path");
            }
        }
    }
    populate_boundary_cells(problem, analysis);

    std::vector<double> component_prescribed_current_a(analysis.component_cells.size(), 0.0);
    std::vector<double> component_prescribed_current_l1_a(analysis.component_cells.size(), 0.0);
    for (std::size_t face_index = 0; face_index < 6; ++face_index) {
        const auto &condition = analysis.boundary[face_index];
        if (condition.kind == BoundaryKind::insulating ||
            condition.kind == BoundaryKind::specified_outward_current_density) {
            continue;
        }
        std::size_t touched_component = no_component;
        bool has_conducting_face_cell = false;
        for (std::size_t cell : analysis.boundary_cells[face_index]) {
            if (!analysis.conducting[cell]) {
                continue;
            }
            has_conducting_face_cell = true;
            const std::size_t component = analysis.component_of_cell[cell];
            if (condition.kind == BoundaryKind::voltage_electrode) {
                analysis.component_anchored[component] = 1;
            } else if (touched_component == no_component) {
                touched_component = component;
            } else if (touched_component != component) {
                return failure(Status::invalid_argument,
                               "one total-current electrode cannot span disconnected conductor components in charge API v1");
            }
        }
        if (!has_conducting_face_cell) {
            return failure(Status::invalid_argument,
                           "a charge electrode must touch at least one active conducting boundary cell");
        }
        if (condition.kind == BoundaryKind::total_current_electrode) {
            component_prescribed_current_a[touched_component] += condition.value;
            component_prescribed_current_l1_a[touched_component] += std::abs(condition.value);
        }
    }
    for (const auto &specified : problem.specified_outward_current_density_faces) {
        const std::size_t component =
            analysis.component_of_cell[specified.face.adjacent_cell];
        const double current_a =
            specified.outward_current_density_a_per_m2 * specified.face.area_m2;
        component_prescribed_current_a[component] += current_a;
        component_prescribed_current_l1_a[component] += std::abs(current_a);
    }

    for (std::size_t component = 0; component < analysis.component_cells.size(); ++component) {
        if (analysis.component_anchored[component]) {
            continue;
        }
        if (problem.gauge != Gauge::zero_mean) {
            return failure(Status::missing_gauge,
                           "every pure-Neumann conductor component requires an explicit zero-mean gauge");
        }
        const double current = component_prescribed_current_a[component];
        const double scale = component_prescribed_current_l1_a[component];
        const double tolerance = 64.0 * std::numeric_limits<double>::epsilon() * scale;
        if (std::abs(current) > tolerance) {
            return failure(Status::incompatible_boundary_current,
                           "pure-Neumann charge boundary currents must sum to zero on each conductor component");
        }
    }
    return {Status::ok, {}, {}};
}

FaceCurrentDensity allocate_fluxes(const DomainAnalysis &analysis) {
    FaceCurrentDensity fluxes;
    fluxes.x.assign(analysis.face_counts[0], 0.0);
    fluxes.y.assign(analysis.face_counts[1], 0.0);
    fluxes.z.assign(analysis.face_counts[2], 0.0);
    return fluxes;
}

double harmonic_mean(double left, double right) {
    if (left == 0.0 || right == 0.0) {
        return 0.0;
    }
    const double smaller = std::min(left, right);
    const double larger = std::max(left, right);
    return smaller * (2.0 / (1.0 + smaller / larger));
}

double electrode_potential(const Problem &problem,
                           const DomainAnalysis &analysis,
                           Face face,
                           const std::vector<double> &potential) {
    const auto &condition = analysis.boundary[static_cast<std::size_t>(face)];
    if (condition.kind == BoundaryKind::voltage_electrode) {
        return condition.value;
    }
    const double area = face_area(problem.grid, face);
    const double half_width = 0.5 * face_spacing(problem.grid, face);
    double conductance_sum = 0.0;
    double weighted_potential = 0.0;
    for (std::size_t cell : analysis.boundary_cells[static_cast<std::size_t>(face)]) {
        if (!analysis.conducting[cell]) {
            continue;
        }
        const double conductance = problem.conductivity_s_per_m[cell] * area / half_width;
        conductance_sum += conductance;
        weighted_potential += conductance * potential[cell];
    }
    return (weighted_potential - condition.value) / conductance_sum;
}

double boundary_flux(const Problem &problem,
                     const DomainAnalysis &analysis,
                     Face face,
                     std::size_t axis,
                     std::size_t structured_face_index,
                     std::size_t cell,
                     const std::vector<double> &potential,
                     double electrode_v) {
    if (const auto *specified =
            analysis.outward_density_by_face[axis][structured_face_index];
        specified != nullptr) {
        return static_cast<double>(specified->face.outward_normal_sign) *
               specified->outward_current_density_a_per_m2;
    }
    if (!analysis.conducting[cell] ||
        analysis.boundary[static_cast<std::size_t>(face)].kind == BoundaryKind::insulating ||
        analysis.boundary[static_cast<std::size_t>(face)].kind ==
            BoundaryKind::specified_outward_current_density) {
        return 0.0;
    }
    const double outward = problem.conductivity_s_per_m[cell] *
                           (potential[cell] - electrode_v) /
                           (0.5 * face_spacing(problem.grid, face));
    return is_min_face(face) ? -outward : outward;
}

double internal_flux(const Problem &problem,
                     const DomainAnalysis &analysis,
                     std::size_t axis,
                     std::size_t face,
                     std::size_t lower,
                     std::size_t upper,
                     double spacing,
                     const std::vector<double> &potential) {
    if (!analysis.conducting[lower] || !analysis.conducting[upper]) {
        return 0.0;
    }
    const auto *potential_jump = analysis.potential_jump_by_face[axis][face];
    const double positive_axis_jump_v =
        potential_jump == nullptr
            ? 0.0
            : static_cast<double>(potential_jump->normal_sign) *
                  potential_jump->potential_jump_v;
    if (const auto *interface = analysis.interface_by_face[axis][face];
        interface != nullptr) {
        const double interface_conductance =
            interface->g_up_s_per_m2 + interface->g_down_s_per_m2;
        if (interface_conductance == 0.0) {
            return 0.0;
        }
        const double resistance =
            0.5 * spacing / problem.conductivity_s_per_m[lower] +
            1.0 / interface_conductance +
            0.5 * spacing / problem.conductivity_s_per_m[upper];
        return -(potential[upper] - potential[lower] - positive_axis_jump_v) /
               resistance;
    }
    const double conductivity = harmonic_mean(problem.conductivity_s_per_m[lower],
                                              problem.conductivity_s_per_m[upper]);
    return -conductivity *
           (potential[upper] - potential[lower] - positive_axis_jump_v) / spacing;
}

void compute_face_fluxes(const Problem &problem,
                         const DomainAnalysis &analysis,
                         const std::vector<double> &potential,
                         FaceCurrentDensity &fluxes) {
    const auto &grid = problem.grid;
    std::array<double, 6> electrode_v{};
    for (std::size_t face = 0; face < 6; ++face) {
        if (analysis.boundary[face].kind == BoundaryKind::voltage_electrode ||
            analysis.boundary[face].kind == BoundaryKind::total_current_electrode) {
            electrode_v[face] = electrode_potential(problem,
                                                     analysis,
                                                     static_cast<Face>(face),
                                                     potential);
        }
    }

    for (std::size_t z = 0; z < grid.nz; ++z) {
        for (std::size_t y = 0; y < grid.ny; ++y) {
            for (std::size_t face_x = 0; face_x <= grid.nx; ++face_x) {
                const std::size_t face = face_x + (grid.nx + 1) * (y + grid.ny * z);
                if (face_x == 0) {
                    const std::size_t cell = cell_index(grid, 0, y, z);
                    fluxes.x[face] = boundary_flux(problem,
                                                  analysis,
                                                  Face::x_min,
                                                  0,
                                                  face,
                                                  cell,
                                                  potential,
                                                  electrode_v[0]);
                } else if (face_x == grid.nx) {
                    const std::size_t cell = cell_index(grid, grid.nx - 1, y, z);
                    fluxes.x[face] = boundary_flux(problem,
                                                  analysis,
                                                  Face::x_max,
                                                  0,
                                                  face,
                                                  cell,
                                                  potential,
                                                  electrode_v[1]);
                } else {
                    fluxes.x[face] = internal_flux(problem,
                                                  analysis,
                                                  0,
                                                  face,
                                                  cell_index(grid, face_x - 1, y, z),
                                                  cell_index(grid, face_x, y, z),
                                                  grid.dx_m,
                                                  potential);
                }
            }
        }
    }
    for (std::size_t z = 0; z < grid.nz; ++z) {
        for (std::size_t face_y = 0; face_y <= grid.ny; ++face_y) {
            for (std::size_t x = 0; x < grid.nx; ++x) {
                const std::size_t face = x + grid.nx * (face_y + (grid.ny + 1) * z);
                if (face_y == 0) {
                    const std::size_t cell = cell_index(grid, x, 0, z);
                    fluxes.y[face] = boundary_flux(problem,
                                                  analysis,
                                                  Face::y_min,
                                                  1,
                                                  face,
                                                  cell,
                                                  potential,
                                                  electrode_v[2]);
                } else if (face_y == grid.ny) {
                    const std::size_t cell = cell_index(grid, x, grid.ny - 1, z);
                    fluxes.y[face] = boundary_flux(problem,
                                                  analysis,
                                                  Face::y_max,
                                                  1,
                                                  face,
                                                  cell,
                                                  potential,
                                                  electrode_v[3]);
                } else {
                    fluxes.y[face] = internal_flux(problem,
                                                  analysis,
                                                  1,
                                                  face,
                                                  cell_index(grid, x, face_y - 1, z),
                                                  cell_index(grid, x, face_y, z),
                                                  grid.dy_m,
                                                  potential);
                }
            }
        }
    }
    for (std::size_t face_z = 0; face_z <= grid.nz; ++face_z) {
        for (std::size_t y = 0; y < grid.ny; ++y) {
            for (std::size_t x = 0; x < grid.nx; ++x) {
                const std::size_t face = x + grid.nx * (y + grid.ny * face_z);
                if (face_z == 0) {
                    const std::size_t cell = cell_index(grid, x, y, 0);
                    fluxes.z[face] = boundary_flux(problem,
                                                  analysis,
                                                  Face::z_min,
                                                  2,
                                                  face,
                                                  cell,
                                                  potential,
                                                  electrode_v[4]);
                } else if (face_z == grid.nz) {
                    const std::size_t cell = cell_index(grid, x, y, grid.nz - 1);
                    fluxes.z[face] = boundary_flux(problem,
                                                  analysis,
                                                  Face::z_max,
                                                  2,
                                                  face,
                                                  cell,
                                                  potential,
                                                  electrode_v[5]);
                } else {
                    fluxes.z[face] = internal_flux(problem,
                                                  analysis,
                                                  2,
                                                  face,
                                                  cell_index(grid, x, y, face_z - 1),
                                                  cell_index(grid, x, y, face_z),
                                                  grid.dz_m,
                                                  potential);
                }
            }
        }
    }
}

void compute_divergence(const Problem &problem,
                        const DomainAnalysis &analysis,
                        const FaceCurrentDensity &fluxes,
                        std::vector<double> &divergence) {
    const auto &grid = problem.grid;
    std::fill(divergence.begin(), divergence.end(), 0.0);
    for (std::size_t z = 0; z < grid.nz; ++z) {
        for (std::size_t y = 0; y < grid.ny; ++y) {
            for (std::size_t x = 0; x < grid.nx; ++x) {
                const std::size_t cell = cell_index(grid, x, y, z);
                if (!analysis.conducting[cell]) {
                    continue;
                }
                const std::size_t x0 = x + (grid.nx + 1) * (y + grid.ny * z);
                const std::size_t y0 = x + grid.nx * (y + (grid.ny + 1) * z);
                const std::size_t z0 = x + grid.nx * (y + grid.ny * z);
                divergence[cell] =
                    (fluxes.x[x0 + 1] - fluxes.x[x0]) / grid.dx_m +
                    (fluxes.y[y0 + grid.nx] - fluxes.y[y0]) / grid.dy_m +
                    (fluxes.z[z0 + grid.nx * grid.ny] - fluxes.z[z0]) / grid.dz_m;
            }
        }
    }
}

void apply_residual(const Problem &problem,
                    const DomainAnalysis &analysis,
                    const std::vector<double> &potential,
                    OperatorWorkspace &workspace) {
    compute_face_fluxes(problem, analysis, potential, workspace.fluxes);
    compute_divergence(problem, analysis, workspace.fluxes, workspace.divergence);
}

double dot_conducting(const std::vector<double> &left,
                      const std::vector<double> &right,
                      const DomainAnalysis &analysis) {
    double result = 0.0;
    for (std::size_t cell : analysis.conducting_cells) {
        result += left[cell] * right[cell];
    }
    return result;
}

double l2_conducting(const std::vector<double> &values,
                     const DomainAnalysis &analysis) {
    double scale = 0.0;
    double sum_squares = 1.0;
    for (std::size_t cell : analysis.conducting_cells) {
        const double value = values[cell];
        if (value == 0.0) {
            continue;
        }
        const double magnitude = std::abs(value);
        if (!std::isfinite(magnitude)) {
            return std::numeric_limits<double>::quiet_NaN();
        }
        if (scale < magnitude) {
            const double ratio = scale / magnitude;
            sum_squares = 1.0 + sum_squares * ratio * ratio;
            scale = magnitude;
        } else {
            const double ratio = magnitude / scale;
            sum_squares += ratio * ratio;
        }
    }
    return scale == 0.0 ? 0.0 : scale * std::sqrt(sum_squares);
}

bool all_finite(const std::vector<double> &values) {
    return std::all_of(values.begin(), values.end(), [](double value) {
        return std::isfinite(value);
    });
}

bool workspace_is_finite(const OperatorWorkspace &workspace) {
    return all_finite(workspace.fluxes.x) && all_finite(workspace.fluxes.y) &&
           all_finite(workspace.fluxes.z) && all_finite(workspace.divergence);
}

std::vector<ChargeInterfaceFluxObservation> interface_observations(
    const Problem &problem,
    const std::vector<double> &potential,
    const FaceCurrentDensity &fluxes) {
    std::vector<ChargeInterfaceFluxObservation> observations;
    observations.reserve(problem.interfaces.size());
    for (const auto &interface : problem.interfaces) {
        std::size_t face = 0;
        if (!structured_face_index(problem.grid, interface.face, face)) {
            throw std::logic_error("validated charge interface lost its structured face");
        }
        const double global_current = interface.face.axis == 0 ? fluxes.x[face]
                                      : interface.face.axis == 1 ? fluxes.y[face]
                                                                 : fluxes.z[face];
        const bool from_is_negative =
            interface.from_cell == interface.face.negative_cell;
        const double from_to_current = from_is_negative ? global_current : -global_current;
        const double spacing = interface.face.axis == 0 ? problem.grid.dx_m
                               : interface.face.axis == 1 ? problem.grid.dy_m
                                                          : problem.grid.dz_m;
        const double from_trace =
            potential[interface.from_cell] -
            from_to_current * 0.5 * spacing /
                problem.conductivity_s_per_m[interface.from_cell];
        const double to_trace =
            potential[interface.to_cell] +
            from_to_current * 0.5 * spacing /
                problem.conductivity_s_per_m[interface.to_cell];
        observations.push_back({interface.face,
                                interface.from_cell,
                                interface.to_cell,
                                interface.g_up_s_per_m2,
                                interface.g_down_s_per_m2,
                                from_trace,
                                to_trace,
                                from_trace - to_trace,
                                from_to_current,
                                global_current});
    }
    return observations;
}

void project_unanchored_zero_mean(std::vector<double> &values,
                                  const DomainAnalysis &analysis) {
    for (std::size_t component = 0; component < analysis.component_cells.size(); ++component) {
        if (analysis.component_anchored[component]) {
            continue;
        }
        const auto &cells = analysis.component_cells[component];
        double mean = 0.0;
        for (std::size_t cell : cells) {
            mean += values[cell];
        }
        mean /= static_cast<double>(cells.size());
        for (std::size_t cell : cells) {
            values[cell] -= mean;
        }
    }
}

Diagnostics diagnostics(const Problem &problem,
                        const DomainAnalysis &analysis,
                        const FaceCurrentDensity &fluxes,
                        const std::vector<double> &physical_residual,
                        std::size_t iterations,
                        double recursive_algebraic_residual,
                        double recomputed_algebraic_residual,
                        double algebraic_tolerance) {
    Diagnostics result;
    result.iterations = iterations;
    result.algebraic_residual_l2_a_per_m3 = recursive_algebraic_residual;
    result.recomputed_algebraic_residual_l2_a_per_m3 = recomputed_algebraic_residual;
    result.algebraic_tolerance_l2_a_per_m3 = algebraic_tolerance;
    result.physical_residual_l2_a_per_m3 = l2_conducting(physical_residual, analysis);
    const double cell_volume_m3 = problem.grid.dx_m * problem.grid.dy_m * problem.grid.dz_m;
    double integrated_sum_squares_a2 = 0.0;
    result.component_net_current_a.assign(analysis.component_cells.size(), 0.0);
    result.component_balance_integrated_l2_a.assign(
        analysis.component_cells.size(), 0.0);
    result.component_boundary_current_l1_a.assign(analysis.component_cells.size(), 0.0);
    result.max_abs_divergence_a_per_m3 = 0.0;
    for (std::size_t cell = 0; cell < physical_residual.size(); ++cell) {
        if (analysis.conducting[cell]) {
            result.max_abs_divergence_a_per_m3 =
                std::max(result.max_abs_divergence_a_per_m3,
                         std::abs(physical_residual[cell]));
            const double imbalance_a = std::abs(physical_residual[cell] * cell_volume_m3);
            result.component_net_current_a[analysis.component_of_cell[cell]] +=
                physical_residual[cell] * cell_volume_m3;
            result.component_balance_integrated_l2_a[
                analysis.component_of_cell[cell]] += imbalance_a * imbalance_a;
            result.max_cell_current_imbalance_a =
                std::max(result.max_cell_current_imbalance_a, imbalance_a);
            integrated_sum_squares_a2 += imbalance_a * imbalance_a;
        }
    }

    const auto &grid = problem.grid;
    const double area_x = grid.dy_m * grid.dz_m;
    const double area_y = grid.dx_m * grid.dz_m;
    const double area_z = grid.dx_m * grid.dy_m;
    for (std::size_t z = 0; z < grid.nz; ++z) {
        for (std::size_t y = 0; y < grid.ny; ++y) {
            const std::size_t min_cell = cell_index(grid, 0, y, z);
            const std::size_t max_cell = cell_index(grid, grid.nx - 1, y, z);
            const double min_current =
                -fluxes.x[(grid.nx + 1) * (y + grid.ny * z)] * area_x;
            const double max_current =
                fluxes.x[grid.nx + (grid.nx + 1) * (y + grid.ny * z)] * area_x;
            result.boundary_outward_current_a[0] += min_current;
            result.boundary_outward_current_a[1] += max_current;
            if (analysis.conducting[min_cell]) {
                result.component_boundary_current_l1_a[
                    analysis.component_of_cell[min_cell]] += std::abs(min_current);
            }
            if (analysis.conducting[max_cell]) {
                result.component_boundary_current_l1_a[
                    analysis.component_of_cell[max_cell]] += std::abs(max_current);
            }
        }
    }
    for (std::size_t z = 0; z < grid.nz; ++z) {
        for (std::size_t x = 0; x < grid.nx; ++x) {
            const std::size_t min_cell = cell_index(grid, x, 0, z);
            const std::size_t max_cell = cell_index(grid, x, grid.ny - 1, z);
            const double min_current =
                -fluxes.y[x + grid.nx * ((grid.ny + 1) * z)] * area_y;
            const double max_current =
                fluxes.y[x + grid.nx * (grid.ny + (grid.ny + 1) * z)] * area_y;
            result.boundary_outward_current_a[2] += min_current;
            result.boundary_outward_current_a[3] += max_current;
            if (analysis.conducting[min_cell]) {
                result.component_boundary_current_l1_a[
                    analysis.component_of_cell[min_cell]] += std::abs(min_current);
            }
            if (analysis.conducting[max_cell]) {
                result.component_boundary_current_l1_a[
                    analysis.component_of_cell[max_cell]] += std::abs(max_current);
            }
        }
    }
    for (std::size_t y = 0; y < grid.ny; ++y) {
        for (std::size_t x = 0; x < grid.nx; ++x) {
            const std::size_t min_cell = cell_index(grid, x, y, 0);
            const std::size_t max_cell = cell_index(grid, x, y, grid.nz - 1);
            const double min_current = -fluxes.z[x + grid.nx * y] * area_z;
            const double max_current =
                fluxes.z[x + grid.nx * (y + grid.ny * grid.nz)] * area_z;
            result.boundary_outward_current_a[4] += min_current;
            result.boundary_outward_current_a[5] += max_current;
            if (analysis.conducting[min_cell]) {
                result.component_boundary_current_l1_a[
                    analysis.component_of_cell[min_cell]] += std::abs(min_current);
            }
            if (analysis.conducting[max_cell]) {
                result.component_boundary_current_l1_a[
                    analysis.component_of_cell[max_cell]] += std::abs(max_current);
            }
        }
    }
    result.net_boundary_current_a =
        std::accumulate(result.boundary_outward_current_a.begin(),
                        result.boundary_outward_current_a.end(),
                        0.0);
    result.boundary_current_l1_a =
        std::accumulate(result.boundary_outward_current_a.begin(),
                        result.boundary_outward_current_a.end(),
                        0.0,
                        [](double sum, double value) { return sum + std::abs(value); });
    std::vector<double> component_source_cut_current_l1_a(
        analysis.component_cells.size(), 0.0);
    double source_cut_current_l1_a = 0.0;
    const std::array<double, 3> internal_face_area_m2{
        problem.grid.dy_m * problem.grid.dz_m,
        problem.grid.dx_m * problem.grid.dz_m,
        problem.grid.dx_m * problem.grid.dy_m,
    };
    for (const auto &jump : problem.impressed_potential_jump_faces) {
        std::size_t face_index = 0;
        if (!structured_face_index(problem.grid, jump.face, face_index)) {
            continue;
        }
        const auto &axis_flux = jump.face.axis == 0
                                    ? fluxes.x
                                    : (jump.face.axis == 1 ? fluxes.y : fluxes.z);
        const double current_a =
            std::abs(axis_flux[face_index]) * internal_face_area_m2[jump.face.axis];
        source_cut_current_l1_a += current_a;
        component_source_cut_current_l1_a[
            analysis.component_of_cell[jump.face.negative_cell]] += current_a;
    }
    result.physical_balance_integrated_l2_a = std::sqrt(integrated_sum_squares_a2);
    for (double &component_l2_a : result.component_balance_integrated_l2_a) {
        component_l2_a = std::sqrt(component_l2_a);
    }
    const double balance_reference_current_l1_a =
        result.boundary_current_l1_a + source_cut_current_l1_a;
    const double relative_balance_tolerance =
        1.0e-10 * balance_reference_current_l1_a;
    const double roundoff_balance_tolerance =
        64.0 * std::numeric_limits<double>::epsilon() *
        balance_reference_current_l1_a;
    result.physical_balance_tolerance_l2_a =
        relative_balance_tolerance + roundoff_balance_tolerance;
    result.max_cell_current_imbalance_tolerance_a =
        relative_balance_tolerance + roundoff_balance_tolerance;
    result.component_net_current_tolerance_a.reserve(
        result.component_boundary_current_l1_a.size());
    for (std::size_t component = 0;
         component < result.component_boundary_current_l1_a.size(); ++component) {
        const double local_l1_a =
            result.component_boundary_current_l1_a[component] +
            component_source_cut_current_l1_a[component];
        result.component_net_current_tolerance_a.push_back(
            1.0e-10 * local_l1_a +
            64.0 * std::numeric_limits<double>::epsilon() * local_l1_a);
    }
    result.net_boundary_tolerance_a =
        relative_balance_tolerance + roundoff_balance_tolerance;
    return result;
}

LinearChargeOperator build_linear_charge_operator(const Problem &problem,
                                                  const DomainAnalysis &analysis) {
    const auto &grid = problem.grid;
    const std::size_t count = problem.conductivity_s_per_m.size();
    LinearChargeOperator op;
    op.internal_edges.reserve(3 * analysis.conducting_cells.size());

    // Normalize diagonal assembly to avoid overflow/underflow for extreme SI
    // conductivities (e.g., sigma ~ 1e308 S/m or nanoscale dx ~ 1e-9 m).
    double max_sigma = 0.0;
    for (std::size_t cell : analysis.conducting_cells) {
        max_sigma = std::max(max_sigma, problem.conductivity_s_per_m[cell]);
    }
    const double inv_sigma_scale = max_sigma > 0.0 ? 1.0 / max_sigma : 1.0;
    const double min_spacing = std::min({grid.dx_m, grid.dy_m, grid.dz_m});
    const double inv_h_scale = min_spacing > 0.0 ? 1.0 / min_spacing : 1.0;

    std::vector<double> diag_raw(count, 0.0);
    std::vector<double> diag_norm(count, 0.0);

    auto register_internal_edge = [&](std::size_t axis,
                                      std::size_t face,
                                      std::size_t lower,
                                      std::size_t upper,
                                      double spacing) {
        if (!analysis.conducting[lower] || !analysis.conducting[upper]) {
            return;
        }
        const double s_lo = problem.conductivity_s_per_m[lower];
        const double s_hi = problem.conductivity_s_per_m[upper];
        const double d_norm = spacing * inv_h_scale;
        if (const auto *interface = analysis.interface_by_face[axis][face];
            interface != nullptr) {
            const double g_i = interface->g_up_s_per_m2 + interface->g_down_s_per_m2;
            if (g_i == 0.0) {
                return;
            }
            const double resistance =
                0.5 * spacing / s_lo + 1.0 / g_i + 0.5 * spacing / s_hi;
            const double inv_r = 1.0 / resistance;
            const double weight = inv_r / spacing;
            const double g_i_norm = (g_i * min_spacing) * inv_sigma_scale;
            const double s_lo_norm = s_lo * inv_sigma_scale;
            const double s_hi_norm = s_hi * inv_sigma_scale;
            const double r_norm =
                0.5 * d_norm / s_lo_norm +
                (g_i_norm > 0.0 ? 1.0 / g_i_norm : 0.0) +
                0.5 * d_norm / s_hi_norm;
            const double w_norm = (std::isfinite(r_norm) && r_norm > 0.0)
                                      ? 1.0 / (r_norm * d_norm)
                                      : 0.0;
            op.internal_edges.push_back(
                {lower, upper, weight, inv_r, spacing, std::isfinite(weight), true});
            if (std::isfinite(weight)) {
                diag_raw[lower] += weight;
                diag_raw[upper] += weight;
            } else {
                diag_raw[lower] = std::numeric_limits<double>::infinity();
                diag_raw[upper] = std::numeric_limits<double>::infinity();
            }
            diag_norm[lower] += w_norm;
            diag_norm[upper] += w_norm;
            return;
        }
        const double sigma_h = harmonic_mean(s_lo, s_hi);
        const double weight = (sigma_h / spacing) / spacing;
        const double sigma_h_norm = harmonic_mean(s_lo * inv_sigma_scale, s_hi * inv_sigma_scale);
        const double w_norm = (sigma_h_norm / d_norm) / d_norm;
        op.internal_edges.push_back(
            {lower, upper, weight, sigma_h, spacing, std::isfinite(weight), false});
        if (std::isfinite(weight)) {
            diag_raw[lower] += weight;
            diag_raw[upper] += weight;
        } else {
            diag_raw[lower] = std::numeric_limits<double>::infinity();
            diag_raw[upper] = std::numeric_limits<double>::infinity();
        }
        diag_norm[lower] += w_norm;
        diag_norm[upper] += w_norm;
    };

    for (std::size_t z = 0; z < grid.nz; ++z) {
        for (std::size_t y = 0; y < grid.ny; ++y) {
            for (std::size_t face_x = 1; face_x < grid.nx; ++face_x) {
                const std::size_t face = face_x + (grid.nx + 1) * (y + grid.ny * z);
                const std::size_t lower = cell_index(grid, face_x - 1, y, z);
                register_internal_edge(0, face, lower, lower + 1, grid.dx_m);
            }
        }
    }
    for (std::size_t z = 0; z < grid.nz; ++z) {
        for (std::size_t face_y = 1; face_y < grid.ny; ++face_y) {
            for (std::size_t x = 0; x < grid.nx; ++x) {
                const std::size_t face = x + grid.nx * (face_y + (grid.ny + 1) * z);
                const std::size_t lower = cell_index(grid, x, face_y - 1, z);
                register_internal_edge(1, face, lower, lower + grid.nx, grid.dy_m);
            }
        }
    }
    const std::size_t xy = grid.nx * grid.ny;
    for (std::size_t face_z = 1; face_z < grid.nz; ++face_z) {
        for (std::size_t y = 0; y < grid.ny; ++y) {
            for (std::size_t x = 0; x < grid.nx; ++x) {
                const std::size_t face = x + grid.nx * (y + grid.ny * face_z);
                const std::size_t lower = cell_index(grid, x, y, face_z - 1);
                register_internal_edge(2, face, lower, lower + xy, grid.dz_m);
            }
        }
    }

    for (std::size_t side = 0; side < 6; ++side) {
        const auto &condition = analysis.boundary[side];
        const Face face_enum = static_cast<Face>(side);
        const double spacing = face_spacing(grid, face_enum);
        const double half_spacing = 0.5 * spacing;
        const double d_norm = spacing * inv_h_scale;
        if (condition.kind == BoundaryKind::voltage_electrode) {
            for (std::size_t cell : analysis.boundary_cells[side]) {
                if (!analysis.conducting[cell]) {
                    continue;
                }
                const double sigma = problem.conductivity_s_per_m[cell];
                op.voltage_terms.push_back({cell, sigma, half_spacing, spacing});
                diag_raw[cell] += (sigma / half_spacing) / spacing;
                diag_norm[cell] += 2.0 * (sigma * inv_sigma_scale) / (d_norm * d_norm);
            }
        } else if (condition.kind == BoundaryKind::total_current_electrode) {
            TotalCurrentElectrodeTerm term;
            term.half_spacing = half_spacing;
            term.spacing = spacing;
            const double area = face_area(grid, face_enum);
            double conductance_sum = 0.0;
            for (std::size_t cell : analysis.boundary_cells[side]) {
                if (!analysis.conducting[cell]) {
                    continue;
                }
                const double sigma = problem.conductivity_s_per_m[cell];
                const double conductance = sigma * area / half_spacing;
                term.cells.push_back(cell);
                term.conductivities.push_back(sigma);
                term.cell_conductances.push_back(conductance);
                conductance_sum += conductance;
            }
            if (conductance_sum > 0.0 && std::isfinite(conductance_sum)) {
                term.inv_conductance_sum = 1.0 / conductance_sum;
                for (std::size_t idx = 0; idx < term.cells.size(); ++idx) {
                    const double share = term.cell_conductances[idx] * term.inv_conductance_sum;
                    const double sigma_norm = term.conductivities[idx] * inv_sigma_scale;
                    const double weight_factor = std::max(0.0, 1.0 - share);
                    diag_raw[term.cells[idx]] +=
                        ((term.conductivities[idx] / half_spacing) / spacing) * weight_factor;
                    diag_norm[term.cells[idx]] +=
                        (2.0 * sigma_norm / (d_norm * d_norm)) * weight_factor;
                }
                op.total_current_terms.push_back(std::move(term));
            }
        }
    }

    // Prefer the exact physical inverse diagonal whenever all conducting cell
    // diagonals lie well away from IEEE-754 overflow/underflow bounds; fall back
    // to normalized inverse diagonals for extreme synthetic scales (e.g. 1e308).
    bool use_raw_diag = !analysis.conducting_cells.empty();
    for (std::size_t cell : analysis.conducting_cells) {
        const double d = diag_raw[cell];
        if (!std::isfinite(d) || d < 1.0e-100 || d > 1.0e100) {
            use_raw_diag = false;
            break;
        }
    }

    op.inv_diag.assign(count, 0.0);
    if (use_raw_diag) {
        for (std::size_t cell : analysis.conducting_cells) {
            op.inv_diag[cell] = 1.0 / diag_raw[cell];
        }
    } else {
        double min_positive_diag = std::numeric_limits<double>::infinity();
        for (std::size_t cell : analysis.conducting_cells) {
            if (diag_norm[cell] > 0.0 && std::isfinite(diag_norm[cell])) {
                min_positive_diag = std::min(min_positive_diag, diag_norm[cell]);
            }
        }
        if (!std::isfinite(min_positive_diag)) {
            min_positive_diag = 1.0;
        }
        for (std::size_t cell : analysis.conducting_cells) {
            if (diag_norm[cell] > 0.0 && std::isfinite(diag_norm[cell])) {
                const double scaled_inv = min_positive_diag / diag_norm[cell];
                op.inv_diag[cell] =
                    std::max(scaled_inv, std::numeric_limits<double>::min());
            } else {
                op.inv_diag[cell] = 1.0;
            }
        }
    }
    return op;
}

void apply_linear_charge_operator(const LinearChargeOperator &op,
                                  const DomainAnalysis &analysis,
                                  const std::vector<double> &input,
                                  std::vector<double> &output) {
    for (std::size_t cell : analysis.conducting_cells) {
        output[cell] = 0.0;
    }
    for (const auto &edge : op.internal_edges) {
        const double diff = input[edge.lower] - input[edge.upper];
        double contribution = 0.0;
        if (edge.direct_weight_finite) {
            contribution = edge.weight * diff;
        } else if (edge.is_mixing) {
            contribution = (edge.sigma_or_inv_r * diff) / edge.spacing;
        } else {
            contribution = (edge.sigma_or_inv_r * (diff / edge.spacing)) / edge.spacing;
        }
        output[edge.lower] += contribution;
        output[edge.upper] -= contribution;
    }
    for (const auto &term : op.voltage_terms) {
        output[term.cell] +=
            (term.conductivity * (input[term.cell] / term.half_spacing)) / term.spacing;
    }
    for (const auto &term : op.total_current_terms) {
        double weighted = 0.0;
        for (std::size_t idx = 0; idx < term.cells.size(); ++idx) {
            weighted += term.cell_conductances[idx] * input[term.cells[idx]];
        }
        const double electrode_v = weighted * term.inv_conductance_sum;
        for (std::size_t idx = 0; idx < term.cells.size(); ++idx) {
            const std::size_t cell = term.cells[idx];
            output[cell] += (term.conductivities[idx] *
                             ((input[cell] - electrode_v) / term.half_spacing)) /
                            term.spacing;
        }
    }
}

thread_local const std::vector<double> *tls_initial_guess = nullptr;

struct ScopedInitialGuess {
    const std::vector<double> *previous = nullptr;

    explicit ScopedInitialGuess(const std::vector<double> *guess)
        : previous(tls_initial_guess) {
        tls_initial_guess = guess;
    }

    ~ScopedInitialGuess() {
        tls_initial_guess = previous;
    }

    ScopedInitialGuess(const ScopedInitialGuess &) = delete;
    ScopedInitialGuess &operator=(const ScopedInitialGuess &) = delete;
};

} // namespace

SolveResult solve(const Problem &problem, const SolverOptions &options) {
    const std::vector<double> *initial_guess = tls_initial_guess;
    try {
    DomainAnalysis analysis;
    if (auto validation = analyze_problem(problem, options, analysis); !validation.ok()) {
        return validation;
    }

    const std::size_t count = problem.conductivity_s_per_m.size();
    OperatorWorkspace workspace{allocate_fluxes(analysis), std::vector<double>(count, 0.0)};
    std::vector<double> potential(count, 0.0);
    apply_residual(problem, analysis, potential, workspace);
    if (!workspace_is_finite(workspace)) {
        return failure(Status::numerical_failure,
                       "charge operator produced a non-finite affine residual");
    }
    const std::vector<double> affine_offset = workspace.divergence;
    std::vector<double> rhs(count, 0.0);
    for (std::size_t cell : analysis.conducting_cells) {
        rhs[cell] = -affine_offset[cell];
    }
    if (!all_finite(rhs)) {
        return failure(Status::numerical_failure, "charge RHS contains a non-finite value");
    }
    const double cell_volume_m3 = problem.grid.dx_m * problem.grid.dy_m * problem.grid.dz_m;
    for (std::size_t component = 0; component < analysis.component_cells.size(); ++component) {
        if (analysis.component_anchored[component]) {
            continue;
        }
        double integrated_sum_a = 0.0;
        double integrated_l1_a = 0.0;
        for (std::size_t cell : analysis.component_cells[component]) {
            const double integrated_rhs_a = rhs[cell] * cell_volume_m3;
            integrated_sum_a += integrated_rhs_a;
            integrated_l1_a += std::abs(integrated_rhs_a);
        }
        const double compatibility_tolerance_a =
            64.0 * std::numeric_limits<double>::epsilon() * integrated_l1_a;
        if (std::abs(integrated_sum_a) > compatibility_tolerance_a) {
            return failure(Status::incompatible_boundary_current,
                           "assembled pure-Neumann charge RHS is incompatible on a conductor component");
        }
    }
    project_unanchored_zero_mean(rhs, analysis);

    const double rhs_norm = l2_conducting(rhs, analysis);
    const double tolerance =
        std::max(options.absolute_tolerance_a_per_m3, options.relative_tolerance * rhs_norm);
    if (!std::isfinite(rhs_norm) || !std::isfinite(tolerance)) {
        return failure(Status::numerical_failure,
                       "charge RHS norm or algebraic tolerance is non-finite");
    }

    const LinearChargeOperator linear_operator =
        build_linear_charge_operator(problem, analysis);

    std::vector<double> residual(count, 0.0);
    std::vector<double> applied(count, 0.0);
    if (initial_guess != nullptr) {
        if (initial_guess->size() != count) {
            return failure(Status::invalid_argument,
                           "charge initial guess length must match grid cell count");
        }
        for (std::size_t cell : analysis.conducting_cells) {
            const double value = (*initial_guess)[cell];
            if (!std::isfinite(value)) {
                return failure(Status::numerical_failure,
                               "charge initial guess contains a non-finite value");
            }
            potential[cell] = value;
        }
        project_unanchored_zero_mean(potential, analysis);
        apply_linear_charge_operator(linear_operator, analysis, potential, applied);
        project_unanchored_zero_mean(applied, analysis);
        for (std::size_t cell : analysis.conducting_cells) {
            residual[cell] = rhs[cell] - applied[cell];
        }
        project_unanchored_zero_mean(residual, analysis);
    } else {
        for (std::size_t cell : analysis.conducting_cells) {
            residual[cell] = rhs[cell];
        }
    }

    std::vector<double> preconditioned(count, 0.0);
    std::vector<double> direction(count, 0.0);
    double algebraic_residual = l2_conducting(residual, analysis);
    for (std::size_t cell : analysis.conducting_cells) {
        preconditioned[cell] = linear_operator.inv_diag[cell] * residual[cell];
    }
    project_unanchored_zero_mean(preconditioned, analysis);
    double r_dot_z = 0.0;
    for (std::size_t cell : analysis.conducting_cells) {
        direction[cell] = preconditioned[cell];
        r_dot_z += residual[cell] * preconditioned[cell];
    }
    if (!std::isfinite(algebraic_residual) || algebraic_residual < 0.0 ||
        !std::isfinite(r_dot_z) || r_dot_z < 0.0) {
        return failure(Status::numerical_failure,
                       "charge recursive residual norm is non-finite");
    }
    std::size_t iterations = 0;
    std::size_t residual_restarts = 0;
    constexpr std::size_t max_residual_restarts = 8;
    bool workspace_matches_potential = false;

    while (algebraic_residual > tolerance && iterations < options.max_iterations) {
        if (r_dot_z <= 0.0) {
            return failure(Status::singular_operator,
                           "charge Jacobi preconditioner produced a non-positive inner product");
        }
        apply_linear_charge_operator(linear_operator, analysis, direction, applied);
        project_unanchored_zero_mean(applied, analysis);
        const double denominator = dot_conducting(direction, applied, analysis);
        if (!std::isfinite(denominator) || denominator <= 0.0) {
            return failure(Status::singular_operator,
                           "charge operator is singular or not positive definite on the gauged conducting domain");
        }
        const double alpha = r_dot_z / denominator;
        if (!std::isfinite(alpha)) {
            return failure(Status::numerical_failure, "charge CG alpha is non-finite");
        }
        for (std::size_t cell : analysis.conducting_cells) {
            potential[cell] += alpha * direction[cell];
            residual[cell] -= alpha * applied[cell];
        }
        project_unanchored_zero_mean(potential, analysis);
        project_unanchored_zero_mean(residual, analysis);
        workspace_matches_potential = false;

        const double next_residual = l2_conducting(residual, analysis);
        if (!std::isfinite(next_residual) || next_residual < 0.0) {
            return failure(Status::numerical_failure,
                           "charge CG iterate or recursive residual is non-finite");
        }
        ++iterations;
        if (next_residual <= tolerance) {
            // Recompute the true finite-volume residual on candidate convergence
            // so recursive residual drift at tight tolerances triggers a clean
            // residual-replacement restart instead of premature exit.
            apply_residual(problem, analysis, potential, workspace);
            if (!workspace_is_finite(workspace) || !all_finite(potential)) {
                return failure(Status::numerical_failure,
                               "charge solution contains a non-finite potential, flux, or balance");
            }
            for (std::size_t cell : analysis.conducting_cells) {
                residual[cell] =
                    rhs[cell] - (workspace.divergence[cell] - affine_offset[cell]);
            }
            project_unanchored_zero_mean(residual, analysis);
            const double true_residual = l2_conducting(residual, analysis);
            if (!std::isfinite(true_residual)) {
                return failure(Status::numerical_failure,
                               "recomputed charge algebraic residual is non-finite");
            }
            workspace_matches_potential = true;
            if (true_residual <= tolerance ||
                residual_restarts >= max_residual_restarts ||
                iterations >= options.max_iterations) {
                algebraic_residual = next_residual;
                break;
            }
            ++residual_restarts;
            workspace_matches_potential = false;
            for (std::size_t cell : analysis.conducting_cells) {
                preconditioned[cell] = linear_operator.inv_diag[cell] * residual[cell];
            }
            project_unanchored_zero_mean(preconditioned, analysis);
            r_dot_z = 0.0;
            for (std::size_t cell : analysis.conducting_cells) {
                direction[cell] = preconditioned[cell];
                r_dot_z += residual[cell] * preconditioned[cell];
            }
            if (!std::isfinite(r_dot_z) || r_dot_z < 0.0) {
                return failure(Status::numerical_failure,
                               "charge CG residual replacement produced a non-finite inner product");
            }
            algebraic_residual = true_residual;
            continue;
        }
        for (std::size_t cell : analysis.conducting_cells) {
            preconditioned[cell] = linear_operator.inv_diag[cell] * residual[cell];
        }
        project_unanchored_zero_mean(preconditioned, analysis);
        const double next_r_dot_z = dot_conducting(residual, preconditioned, analysis);
        if (!std::isfinite(next_r_dot_z) || next_r_dot_z < 0.0) {
            return failure(Status::numerical_failure,
                           "charge CG iterate or recursive residual is non-finite");
        }
        const double beta = next_r_dot_z / r_dot_z;
        if (!std::isfinite(beta)) {
            return failure(Status::numerical_failure, "charge CG beta is non-finite");
        }
        for (std::size_t cell : analysis.conducting_cells) {
            direction[cell] = preconditioned[cell] + beta * direction[cell];
        }
        algebraic_residual = next_residual;
        r_dot_z = next_r_dot_z;
    }
    if (algebraic_residual > tolerance) {
        return failure(Status::did_not_converge,
                       "charge CG did not converge within the requested iteration budget");
    }

    if (!workspace_matches_potential) {
        apply_residual(problem, analysis, potential, workspace);
        if (!workspace_is_finite(workspace) || !all_finite(potential)) {
            return failure(Status::numerical_failure,
                           "charge solution contains a non-finite potential, flux, or balance");
        }
    }
    std::vector<double> recomputed_residual(count, 0.0);
    for (std::size_t cell : analysis.conducting_cells) {
        recomputed_residual[cell] =
            rhs[cell] - (workspace.divergence[cell] - affine_offset[cell]);
    }
    project_unanchored_zero_mean(recomputed_residual, analysis);
    const double recomputed_algebraic_residual =
        l2_conducting(recomputed_residual, analysis);
    if (!std::isfinite(recomputed_algebraic_residual)) {
        return failure(Status::numerical_failure,
                       "recomputed charge algebraic residual is non-finite");
    }
    if (recomputed_algebraic_residual > tolerance) {
        return failure(Status::did_not_converge,
                       "recomputed charge algebraic residual exceeds the requested tolerance");
    }
    Solution solution;
    solution.potential_v = std::move(potential);
    solution.face_current_density_a_per_m2 = std::move(workspace.fluxes);
    solution.diagnostics = diagnostics(problem,
                                       analysis,
                                       solution.face_current_density_a_per_m2,
                                       workspace.divergence,
                                       iterations,
                                       algebraic_residual,
                                       recomputed_algebraic_residual,
                                       tolerance);
    const auto &diagnostic = solution.diagnostics;
    if (!std::isfinite(diagnostic.physical_balance_integrated_l2_a) ||
        !std::isfinite(diagnostic.max_cell_current_imbalance_a) ||
        !std::isfinite(diagnostic.net_boundary_current_a)) {
        return failure(Status::numerical_failure,
                       "charge physical balance diagnostics contain a non-finite value");
    }
    bool component_balance_failed = false;
    for (std::size_t component = 0;
         component < diagnostic.component_net_current_a.size();
         ++component) {
        component_balance_failed =
            component_balance_failed ||
            std::abs(diagnostic.component_net_current_a[component]) >
                diagnostic.component_net_current_tolerance_a[component] ||
            diagnostic.component_balance_integrated_l2_a[component] >
                diagnostic.component_net_current_tolerance_a[component];
    }
    if (diagnostic.physical_balance_integrated_l2_a >
            diagnostic.physical_balance_tolerance_l2_a ||
        diagnostic.max_cell_current_imbalance_a >
            diagnostic.max_cell_current_imbalance_tolerance_a ||
        std::abs(diagnostic.net_boundary_current_a) >
            diagnostic.net_boundary_tolerance_a ||
        component_balance_failed) {
        return failure(Status::balance_failure,
                       "charge solution failed an integrated cell or boundary current balance gate");
    }
    for (std::size_t face = 0; face < analysis.boundary.size(); ++face) {
        const auto &condition = analysis.boundary[face];
        if (condition.kind == BoundaryKind::total_current_electrode) {
            solution.resolved_electrode_potentials.push_back(
                {static_cast<Face>(face),
                 electrode_potential(problem,
                                     analysis,
                                     static_cast<Face>(face),
                                     solution.potential_v),
                 condition.value});
        }
    }
    auto interface_flux_observations = interface_observations(
        problem, solution.potential_v, solution.face_current_density_a_per_m2);
    static std::atomic<std::uint64_t> next_snapshot_identity{1};
    const std::uint64_t snapshot_identity =
        next_snapshot_identity.fetch_add(1, std::memory_order_relaxed);
    if (snapshot_identity == 0) {
        return failure(Status::numerical_failure,
                       "accepted charge snapshot identity space was exhausted");
    }
    solution.accepted_snapshot_ = std::shared_ptr<const AcceptedChargeSnapshot>(
        new AcceptedChargeSnapshot(snapshot_identity,
                                   problem.grid,
                                   problem.conductivity_s_per_m,
                                   problem.active_cells,
                                   solution.potential_v,
                                   solution.face_current_density_a_per_m2,
                                   problem.interfaces,
                                   problem.impressed_potential_jump_faces,
                                   std::move(interface_flux_observations)));
    solution.provenance = {api_version,
                           problem.impressed_potential_jump_faces.empty()
                               ? operator_version
                               : source_cut_operator_version,
                           problem.interfaces.empty() ? std::string_view{}
                                                      : mixing_operator_version,
                           solver_version,
                           residual_version};
    return {Status::ok, {}, std::move(solution)};
    } catch (const std::bad_alloc &) {
        return failure(Status::invalid_argument,
                       "charge grid or solver buffers exceed available allocation capacity");
    } catch (const std::length_error &) {
        return failure(Status::invalid_argument,
                       "charge grid or solver buffer length exceeds the implementation limit");
    }
}

namespace detail {

SolveResult solve_with_initial_guess(const Problem &problem,
                                     const SolverOptions &options,
                                     const std::vector<double> *initial_guess) {
    const ScopedInitialGuess guard(initial_guess);
    return solve(problem, options);
}

} // namespace detail

std::vector<CellCurrentDensity>
reconstruct_cell_current_density(const Grid &grid,
                                 const FaceCurrentDensity &face_current_density) {
    std::size_t count = 0;
    std::array<std::size_t, 3> expected_faces{};
    if (!cell_count(grid, count) || !face_counts(grid, expected_faces) ||
        face_current_density.x.size() != expected_faces[0] ||
        face_current_density.y.size() != expected_faces[1] ||
        face_current_density.z.size() != expected_faces[2]) {
        throw std::invalid_argument("charge face-current dimensions do not match the grid");
    }
    std::vector<CellCurrentDensity> result(count);
    for (std::size_t z = 0; z < grid.nz; ++z) {
        for (std::size_t y = 0; y < grid.ny; ++y) {
            for (std::size_t x = 0; x < grid.nx; ++x) {
                const std::size_t cell = cell_index(grid, x, y, z);
                const std::size_t x_low = x + (grid.nx + 1) * (y + grid.ny * z);
                const std::size_t x_high = x_low + 1;
                const std::size_t y_low = x + grid.nx * (y + (grid.ny + 1) * z);
                const std::size_t y_high = y_low + grid.nx;
                const std::size_t z_low = x + grid.nx * (y + grid.ny * z);
                const std::size_t z_high = z_low + grid.nx * grid.ny;
                result[cell] = {
                    0.5 * (face_current_density.x[x_low] +
                           face_current_density.x[x_high]),
                    0.5 * (face_current_density.y[y_low] +
                           face_current_density.y[y_high]),
                    0.5 * (face_current_density.z[z_low] +
                           face_current_density.z[z_high]),
                };
            }
        }
    }
    return result;
}

} // namespace fullmag::fdm::cpu::transport::v1
