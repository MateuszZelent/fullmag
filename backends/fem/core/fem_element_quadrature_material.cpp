#include "core/fem_element_quadrature_material.hpp"

#include <algorithm>
#include <cmath>
#include <cstring>
#include <stdexcept>
#include <string>
#include <utility>

namespace fullmag::fem {
namespace {

constexpr std::uint64_t kFnvOffsetBasis = 14695981039346656037ULL;
constexpr std::uint64_t kFnvPrime = 1099511628211ULL;
constexpr std::uint64_t kElementMapContractVersion = 1ULL;
constexpr std::uint64_t kMaterialRealizationContractVersion = 1ULL;

void hash_byte(std::uint64_t &hash, std::uint8_t byte) noexcept {
    hash ^= byte;
    hash *= kFnvPrime;
}

void hash_u64(std::uint64_t &hash, std::uint64_t value) noexcept {
    for (unsigned shift = 0; shift != 64; shift += 8) {
        hash_byte(hash, static_cast<std::uint8_t>((value >> shift) & 0xffU));
    }
}

void hash_double(std::uint64_t &hash, double value) noexcept {
    std::uint64_t bits = 0;
    static_assert(sizeof(bits) == sizeof(value), "FEM map digest requires IEEE-754 double width");
    std::memcpy(&bits, &value, sizeof(bits));
    hash_u64(hash, bits);
}

void require_p1_extent(
    const std::vector<double> &values,
    std::size_t node_count,
    const char *name)
{
    if (values.size() != node_count) {
        throw std::invalid_argument(
            std::string(name) + " has length " + std::to_string(values.size()) +
            " but node_count=" + std::to_string(node_count));
    }
    for (std::size_t node = 0; node < values.size(); ++node) {
        if (!std::isfinite(values[node])) {
            throw std::invalid_argument(
                std::string(name) + " contains NaN/Inf at node " + std::to_string(node));
        }
    }
}

void require_aos3_extent(
    const std::vector<double> &values,
    std::size_t node_count,
    const char *name)
{
    const std::size_t expected = node_count * 3u;
    if (values.size() != expected) {
        throw std::invalid_argument(
            std::string(name) + " has length " + std::to_string(values.size()) +
            " but expected 3 * node_count=" + std::to_string(expected));
    }
    for (std::size_t value = 0; value < values.size(); ++value) {
        if (!std::isfinite(values[value])) {
            throw std::invalid_argument(
                std::string(name) + " contains NaN/Inf at AOS-3 value " +
                std::to_string(value));
        }
    }
}

const char *coefficient_location_name(MaterialCoefficientLocation location) noexcept {
    switch (location) {
    case MaterialCoefficientLocation::uniform:
        return "uniform";
    case MaterialCoefficientLocation::nodal_p1:
        return "nodal_p1";
    case MaterialCoefficientLocation::element_dg0:
        return "element_dg0";
    }
    return "unknown";
}

void require_coefficient(
    MaterialCoefficientValues &coefficient,
    std::size_t node_count,
    std::size_t element_count,
    const std::vector<std::size_t> &active_element_ordinals,
    bool strictly_positive,
    const char *name)
{
    std::size_t expected = 0;
    switch (coefficient.location) {
    case MaterialCoefficientLocation::uniform:
        expected = 1u;
        break;
    case MaterialCoefficientLocation::nodal_p1:
        expected = node_count;
        break;
    case MaterialCoefficientLocation::element_dg0:
        expected = element_count;
        break;
    default:
        throw std::invalid_argument(std::string(name) + " has an unknown coefficient location");
    }
    if (coefficient.values.size() != expected) {
        throw std::invalid_argument(
            std::string(name) + " values for " + coefficient_location_name(coefficient.location) +
            " have length " + std::to_string(coefficient.values.size()) +
            " but expected " + std::to_string(expected));
    }
    // A dense curved mesh may contain millions of DG0 elements. The runtime
    // emits active ordinals in increasing order. Validate those in one pass.
    const bool sorted = std::is_sorted(active_element_ordinals.begin(), active_element_ordinals.end());
    auto active = active_element_ordinals.begin();
    for (std::size_t value = 0; value < coefficient.values.size(); ++value) {
        const double current = coefficient.values[value];
        bool require_positive_here = strictly_positive;
        if (strictly_positive &&
            coefficient.location == MaterialCoefficientLocation::element_dg0) {
            if (sorted) {
                require_positive_here = active != active_element_ordinals.end() && *active == value;
                if (require_positive_here) ++active;
            } else {
                require_positive_here = std::find(active_element_ordinals.begin(),
                    active_element_ordinals.end(), value) != active_element_ordinals.end();
            }
        }
        if (!std::isfinite(current) || (require_positive_here ? current <= 0.0 : current < 0.0)) {
            throw std::invalid_argument(
                std::string(name) + " must be finite and " +
                (require_positive_here ? "> 0" : ">= 0") + " at " +
                coefficient_location_name(coefficient.location) + " value " +
                std::to_string(value));
        }
        if (!require_positive_here && current == 0.0) {
            coefficient.values[value] = 0.0;
        }
    }
}

constexpr std::array<std::array<double, 3>, 6> kTriangleDegree4Barycentric = {{
    {0.108103018168070227362, 0.445948490915964886319, 0.445948490915964886319},
    {0.445948490915964886319, 0.108103018168070227362, 0.445948490915964886319},
    {0.445948490915964886319, 0.445948490915964886319, 0.108103018168070227362},
    {0.816847572980458513081, 0.091576213509770743459, 0.091576213509770743459},
    {0.091576213509770743459, 0.816847572980458513081, 0.091576213509770743459},
    {0.091576213509770743459, 0.091576213509770743459, 0.816847572980458513081},
}};
constexpr std::array<double, 6> kTriangleDegree4Weights = {
    0.223381589678011465695,
    0.223381589678011465695,
    0.223381589678011465695,
    0.109951743655321867638,
    0.109951743655321867638,
    0.109951743655321867638,
};
// 3-point Gauss-Legendre on [0, 1], exact up to degree 5.
constexpr std::array<double, 3> kIntervalGl3Nodes = {
    0.112701665379258311482073460021760,
    0.5,
    0.887298334620741688517926539978240,
};
constexpr std::array<double, 3> kIntervalGl3Weights = {
    0.277777777777777777777777777777778,
    0.444444444444444444444444444444444,
    0.277777777777777777777777777777778,
};

double det3_cols(
    const std::array<double, 3> &c0,
    const std::array<double, 3> &c1,
    const std::array<double, 3> &c2) noexcept
{
    return c0[0] * (c1[1] * c2[2] - c1[2] * c2[1])
         - c0[1] * (c1[0] * c2[2] - c1[2] * c2[0])
         + c0[2] * (c1[0] * c2[1] - c1[1] * c2[0]);
}

} // namespace

bool build_mixed_p1_element_topology(
    MixedElementKind kind,
    const std::uint64_t *node_ids,
    std::size_t arity,
    const double *nodes_xyz,
    std::size_t node_count,
    MixedP1ElementMaterialTopology &out_topology)
{
    out_topology = {};
    out_topology.kind = kind;
    out_topology.arity = arity;
    if (node_ids == nullptr || nodes_xyz == nullptr || arity == 0u || arity > 8u) {
        return false;
    }
    for (std::size_t i = 0; i < arity; ++i) {
        if (node_ids[i] >= node_count) {
            return false;
        }
        out_topology.node_ids[i] = node_ids[i];
    }
    const auto pt = [nodes_xyz](std::uint64_t id) -> std::array<double, 3> {
        const std::size_t b = static_cast<std::size_t>(id) * 3u;
        return {nodes_xyz[b + 0u], nodes_xyz[b + 1u], nodes_xyz[b + 2u]};
    };

    if (kind == MixedElementKind::tet4) {
        if (arity != 4u) {
            return false;
        }
        const auto p0 = pt(node_ids[0]), p1 = pt(node_ids[1]),
                   p2 = pt(node_ids[2]), p3 = pt(node_ids[3]);
        const double vol = std::abs(det3_cols(
            {p1[0] - p0[0], p1[1] - p0[1], p1[2] - p0[2]},
            {p2[0] - p0[0], p2[1] - p0[1], p2[2] - p0[2]},
            {p3[0] - p0[0], p3[1] - p0[1], p3[2] - p0[2]})) / 6.0;
        if (!std::isfinite(vol) || vol <= 0.0) {
            return false;
        }
        out_topology.volume_m3 = vol;
        for (std::size_t a = 0; a < 4u; ++a) {
            out_topology.nodal_volumes_m3[a] = vol * 0.25;
            for (std::size_t b = 0; b < 4u; ++b) {
                out_topology.mass_matrix_m3[a * 4u + b] =
                    (a == b ? 2.0 : 1.0) * vol / 20.0;
            }
        }
        return true;
    }

    if (kind == MixedElementKind::prism6) {
        if (arity != 6u) {
            return false;
        }
        std::array<std::array<double, 3>, 6> verts{};
        for (std::size_t a = 0; a < 6u; ++a) {
            verts[a] = pt(node_ids[a]);
        }
        double total_vol = 0.0;
        for (std::size_t t = 0; t < kTriangleDegree4Barycentric.size(); ++t) {
            const double l0 = kTriangleDegree4Barycentric[t][0];
            const double l1 = kTriangleDegree4Barycentric[t][1];
            const double l2 = kTriangleDegree4Barycentric[t][2];
            const double wt = kTriangleDegree4Weights[t];
            for (std::size_t z = 0; z < kIntervalGl3Nodes.size(); ++z) {
                const double zeta = kIntervalGl3Nodes[z];
                const double omz = 1.0 - zeta;
                const std::array<double, 6> n = {
                    l0 * omz, l1 * omz, l2 * omz,
                    l0 * zeta, l1 * zeta, l2 * zeta,
                };
                const std::array<double, 6> dn_xi = {
                    -omz, omz, 0.0, -zeta, zeta, 0.0,
                };
                const std::array<double, 6> dn_eta = {
                    -omz, 0.0, omz, -zeta, 0.0, zeta,
                };
                const std::array<double, 6> dn_zeta = {
                    -l0, -l1, -l2, l0, l1, l2,
                };
                std::array<double, 3> j_xi{}, j_eta{}, j_zeta{};
                for (std::size_t a = 0; a < 6u; ++a) {
                    for (std::size_t c = 0; c < 3u; ++c) {
                        j_xi[c] += dn_xi[a] * verts[a][c];
                        j_eta[c] += dn_eta[a] * verts[a][c];
                        j_zeta[c] += dn_zeta[a] * verts[a][c];
                    }
                }
                const double det_j = std::abs(det3_cols(j_xi, j_eta, j_zeta));
                const double wq = 0.5 * wt * kIntervalGl3Weights[z] * det_j;
                total_vol += wq;
                for (std::size_t a = 0; a < 6u; ++a) {
                    out_topology.nodal_volumes_m3[a] += wq * n[a];
                    for (std::size_t b = 0; b < 6u; ++b) {
                        out_topology.mass_matrix_m3[a * 6u + b] += wq * n[a] * n[b];
                    }
                }
            }
        }
        if (!std::isfinite(total_vol) || total_vol <= 0.0) {
            return false;
        }
        out_topology.volume_m3 = total_vol;
        return true;
    }

    // Nonmagnetic air transition elements (e.g. pyramid5/hex8) stay inactive.
    out_topology.volume_m3 = 0.0;
    return true;
}

P1TetrahedralMaterialRealization::P1TetrahedralMaterialRealization(
    std::size_t node_count,
    std::vector<P1TetrahedronMaterialTopology> elements,
    std::vector<std::size_t> active_element_ordinals,
    MaterialCoefficientValues ms,
    MaterialCoefficientValues a)
    : node_count_(node_count),
      elements_(std::move(elements)),
      active_element_ordinals_(std::move(active_element_ordinals)),
      ms_(std::move(ms)),
      a_(std::move(a))
{
    active_element_ordinals_sorted_ = std::is_sorted(
        active_element_ordinals_.begin(), active_element_ordinals_.end());
    if (node_count_ == 0u) {
        throw std::invalid_argument("material realization requires node_count > 0");
    }
    if (elements_.empty()) {
        throw std::invalid_argument("material realization requires at least one ordered P1 tetrahedron");
    }
    if (active_element_ordinals_.empty()) {
        throw std::invalid_argument("material realization requires a non-empty active-element scope");
    }

    for (std::size_t element = 0; element < elements_.size(); ++element) {
        const P1TetrahedronMaterialTopology &topology = elements_[element];
        if (!std::isfinite(topology.volume_m3) || topology.volume_m3 <= 0.0) {
            throw std::invalid_argument(
                "P1 tetrahedron has non-positive/non-finite volume at element " +
                std::to_string(element));
        }
        for (std::size_t local_node = 0; local_node < topology.node_ids.size(); ++local_node) {
            const std::uint64_t node = topology.node_ids[local_node];
            if (node >= node_count_) {
                throw std::invalid_argument(
                    "P1 tetrahedron references node outside node_count at element " +
                    std::to_string(element));
            }
            for (std::size_t prior_node = 0; prior_node < local_node; ++prior_node) {
                if (node == topology.node_ids[prior_node]) {
                    throw std::invalid_argument(
                        "P1 tetrahedron has duplicate node ID at element " +
                        std::to_string(element));
                }
            }
        }
    }
    for (std::size_t active_index = 0; active_index < active_element_ordinals_.size(); ++active_index) {
        const std::size_t ordinal = active_element_ordinals_[active_index];
        if (ordinal >= elements_.size()) {
            throw std::invalid_argument(
                "active-element scope references ordinal outside ordered topology at index " +
                std::to_string(active_index));
        }
        for (std::size_t prior = 0; prior < active_index; ++prior) {
            if (ordinal == active_element_ordinals_[prior]) {
                throw std::invalid_argument(
                    "active-element scope contains a duplicate ordinal at index " +
                    std::to_string(active_index));
            }
        }
    }

    require_coefficient(
        ms_, node_count_, elements_.size(), active_element_ordinals_, true, "Ms");
    require_coefficient(
        a_, node_count_, elements_.size(), active_element_ordinals_, false, "A");

    std::uint64_t digest = kFnvOffsetBasis;
    hash_u64(digest, kMaterialRealizationContractVersion);
    hash_u64(digest, static_cast<std::uint64_t>(node_count_));
    hash_u64(digest, static_cast<std::uint64_t>(elements_.size()));
    for (std::size_t element = 0; element < elements_.size(); ++element) {
        hash_u64(digest, static_cast<std::uint64_t>(element));
        for (const std::uint64_t node : elements_[element].node_ids) {
            hash_u64(digest, node);
        }
        hash_double(digest, elements_[element].volume_m3);
    }
    hash_u64(digest, static_cast<std::uint64_t>(active_element_ordinals_.size()));
    for (const std::size_t ordinal : active_element_ordinals_) {
        hash_u64(digest, static_cast<std::uint64_t>(ordinal));
    }
    const auto hash_coefficient = [&digest](const MaterialCoefficientValues &coefficient) {
        hash_u64(digest, static_cast<std::uint64_t>(coefficient.location));
        hash_u64(digest, static_cast<std::uint64_t>(coefficient.values.size()));
        for (const double value : coefficient.values) {
            hash_double(digest, value);
        }
    };
    hash_coefficient(ms_);
    hash_coefficient(a_);
    material_realization_hash_ = digest;
}

P1TetrahedralMaterialRealization::P1TetrahedralMaterialRealization(
    std::size_t node_count,
    std::vector<MixedP1ElementMaterialTopology> elements,
    std::vector<std::size_t> active_element_ordinals,
    MaterialCoefficientValues ms,
    MaterialCoefficientValues a,
    std::vector<std::array<double, 20>> active_determinants)
    : node_count_(node_count),
      mixed_elements_(std::move(elements)),
      active_determinants_(std::move(active_determinants)),
      is_mixed_(true),
      active_element_ordinals_(std::move(active_element_ordinals)),
      ms_(std::move(ms)),
      a_(std::move(a))
{
    active_element_ordinals_sorted_ = std::is_sorted(
        active_element_ordinals_.begin(), active_element_ordinals_.end());
    if (node_count_ == 0u) {
        throw std::invalid_argument("material realization requires node_count > 0");
    }
    if (mixed_elements_.empty()) {
        throw std::invalid_argument("mixed material realization requires at least one element");
    }
    if (active_element_ordinals_.empty()) {
        throw std::invalid_argument("material realization requires a non-empty active-element scope");
    }
    for (std::size_t element = 0; element < mixed_elements_.size(); ++element) {
        const auto &topo = mixed_elements_[element];
        if (topo.arity == 0u || topo.arity > 8u) {
            throw std::invalid_argument("mixed element has invalid arity");
        }
        for (std::size_t a = 0; a < topo.arity; ++a) {
            if (topo.node_ids[a] >= node_count_) {
                throw std::invalid_argument("mixed element references node outside node_count");
            }
            for (std::size_t p = 0; p < a; ++p) {
                if (topo.node_ids[a] == topo.node_ids[p]) {
                    throw std::invalid_argument("mixed element has duplicate node ID");
                }
            }
        }
    }
    for (std::size_t i = 0; i < active_element_ordinals_.size(); ++i) {
        const std::size_t ordinal = active_element_ordinals_[i];
        if (ordinal >= mixed_elements_.size()) {
            throw std::invalid_argument("active-element scope ordinal out of bounds");
        }
        const auto &topo = mixed_elements_[ordinal];
        if (topo.kind == MixedElementKind::inactive_nonmagnetic ||
            !std::isfinite(topo.volume_m3) || topo.volume_m3 <= 0.0) {
            throw std::invalid_argument(
                "active mixed element requires tet4 or prism6 geometry with positive volume");
        }
        const auto first = active_element_ordinals_sorted_ && i > 0 ? i - 1 : 0u;
        for (std::size_t p = first; p < i; ++p) {
            if (ordinal == active_element_ordinals_[p]) {
                throw std::invalid_argument("active-element scope contains a duplicate ordinal");
            }
        }
    }

    if (!active_determinants_.empty()) {
        if (active_determinants_.size() != active_element_ordinals_.size()) {
            throw std::invalid_argument("Curved Jacobian count differs from the active element count");
        }
        for (std::size_t i = 0; i < active_determinants_.size(); ++i) {
            const auto &cell = mixed_elements_[active_element_ordinals_[i]];
            if (!cell.mapped_mass || cell.kind != MixedElementKind::tet4 || cell.arity != 4u) {
                throw std::invalid_argument("Curved Jacobians require mapped Tet4 mass");
            }
            double sum = 0.;
            for (double coefficient : active_determinants_[i]) {
                if (!std::isfinite(coefficient) || coefficient <= 0.) {
                    throw std::invalid_argument("Invalid curved Jacobian coefficient");
                }
                sum += coefficient;
            }
            if (!std::isfinite(sum) || std::abs(sum / 120. - cell.volume_m3) > 1.e-12 * cell.volume_m3) {
                throw std::invalid_argument("Curved Jacobian and mass volumes differ");
            }
        }
    }

    require_coefficient(
        ms_, node_count_, mixed_elements_.size(), active_element_ordinals_, true, "Ms");
    require_coefficient(
        a_, node_count_, mixed_elements_.size(), active_element_ordinals_, false, "A");

    std::uint64_t digest = kFnvOffsetBasis;
    hash_u64(digest, kMaterialRealizationContractVersion + 1ULL);
    hash_u64(digest, static_cast<std::uint64_t>(node_count_));
    hash_u64(digest, static_cast<std::uint64_t>(mixed_elements_.size()));
    for (std::size_t element = 0; element < mixed_elements_.size(); ++element) {
        const auto &topo = mixed_elements_[element];
        hash_u64(digest, static_cast<std::uint64_t>(element));
        hash_u64(digest, static_cast<std::uint64_t>(topo.kind));
        hash_u64(digest, static_cast<std::uint64_t>(topo.arity));
        for (std::size_t a = 0; a < topo.arity; ++a) {
            hash_u64(digest, topo.node_ids[a]);
        }
        hash_double(digest, topo.volume_m3);
        if (topo.mapped_mass) {
            // Equal volumes need not have equal moments on curved cells.
            hash_u64(digest, 0x54455431304d4153ULL);
            for (std::size_t i = 0; i < topo.arity * topo.arity; ++i) {
                hash_double(digest, topo.mass_matrix_m3[i]);
            }
        }
    }
    if (!active_determinants_.empty()) {
        hash_u64(digest, 0x5445543130444554ULL);
        for (const auto &det : active_determinants_) {
            for (double value : det) hash_double(digest, value);
        }
    }
    hash_u64(digest, static_cast<std::uint64_t>(active_element_ordinals_.size()));
    for (const std::size_t ordinal : active_element_ordinals_) {
        hash_u64(digest, static_cast<std::uint64_t>(ordinal));
    }
    const auto hash_coefficient = [&digest](const MaterialCoefficientValues &coefficient) {
        hash_u64(digest, static_cast<std::uint64_t>(coefficient.location));
        hash_u64(digest, static_cast<std::uint64_t>(coefficient.values.size()));
        for (const double value : coefficient.values) {
            hash_double(digest, value);
        }
    };
    hash_coefficient(ms_);
    hash_coefficient(a_);
    material_realization_hash_ = digest;
}

std::size_t P1TetrahedralMaterialRealization::node_count() const noexcept {
    return node_count_;
}

std::size_t P1TetrahedralMaterialRealization::element_count() const noexcept {
    return is_mixed_ ? mixed_elements_.size() : elements_.size();
}

const std::vector<std::size_t> &P1TetrahedralMaterialRealization::active_element_ordinals() const noexcept {
    return active_element_ordinals_;
}

const P1TetrahedronMaterialTopology &P1TetrahedralMaterialRealization::element_topology(
    std::size_t element_ordinal) const
{
    if (is_mixed_) {
        throw std::logic_error("tetrahedral element_topology accessor unavailable on mixed realization");
    }
    return elements_.at(element_ordinal);
}

bool P1TetrahedralMaterialRealization::has_mixed_topology() const noexcept {
    return is_mixed_;
}

const MixedP1ElementMaterialTopology &P1TetrahedralMaterialRealization::mixed_element_topology(
    std::size_t element_ordinal) const
{
    if (!is_mixed_) {
        throw std::logic_error("mixed_element_topology accessor unavailable on tetrahedral-only realization");
    }
    return mixed_elements_.at(element_ordinal);
}

std::vector<double> P1TetrahedralMaterialRealization::ms_weighted_nodal_mass() const {
    std::vector<double> weights(node_count_, 0.0);
    for (const std::size_t element : active_element_ordinals_) {
        const auto get_ms = [&](std::uint64_t node) -> double {
            switch (ms_.location) {
            case MaterialCoefficientLocation::element_dg0:
                return ms_.values[element];
            case MaterialCoefficientLocation::nodal_p1:
                return ms_.values[static_cast<std::size_t>(node)];
            case MaterialCoefficientLocation::uniform:
                return ms_.values[0];
            }
            return 0.0;
        };
        if (is_mixed_) {
            const auto &topo = mixed_elements_[element];
            for (std::size_t a = 0; a < topo.arity; ++a) {
                const std::uint64_t node = topo.node_ids[a];
                weights[static_cast<std::size_t>(node)] += get_ms(node) * topo.nodal_volumes_m3[a];
            }
        } else {
            const auto &topo = elements_[element];
            const double nodal_vol = topo.volume_m3 * 0.25;
            for (std::size_t a = 0; a < 4u; ++a) {
                const std::uint64_t node = topo.node_ids[a];
                weights[static_cast<std::size_t>(node)] += get_ms(node) * nodal_vol;
            }
        }
    }
    return weights;
}

MaterialCoefficientLocation P1TetrahedralMaterialRealization::ms_location() const noexcept {
    return ms_.location;
}

MaterialCoefficientLocation P1TetrahedralMaterialRealization::a_location() const noexcept {
    return a_.location;
}

const std::vector<double> &P1TetrahedralMaterialRealization::ms_values() const noexcept {
    return ms_.values;
}

const std::vector<double> &P1TetrahedralMaterialRealization::a_values() const noexcept {
    return a_.values;
}

double P1TetrahedralMaterialRealization::ms_a_per_m(std::size_t element_ordinal) const {
    if (ms_.location != MaterialCoefficientLocation::element_dg0) {
        throw std::logic_error("DG0 Ms accessor requires element_dg0 Ms");
    }
    return ms_.values.at(element_ordinal);
}

double P1TetrahedralMaterialRealization::a_j_per_m(std::size_t element_ordinal) const {
    if (a_.location != MaterialCoefficientLocation::element_dg0) {
        throw std::logic_error("DG0 A accessor requires element_dg0 A");
    }
    return a_.values.at(element_ordinal);
}

double P1TetrahedralMaterialRealization::ms_weighted_mass_bilinear(
    const std::vector<double> &left_p1_nodal_values,
    const std::vector<double> &right_p1_nodal_values) const
{
    if (ms_.location != MaterialCoefficientLocation::element_dg0) {
        throw std::logic_error("exact M_Ms primitive is available only for element_dg0 Ms");
    }
    require_p1_extent(left_p1_nodal_values, node_count_, "left P1 nodal values");
    require_p1_extent(right_p1_nodal_values, node_count_, "right P1 nodal values");
    double result = 0.0;
    for (const std::size_t element : active_element_ordinals_) {
        if (is_mixed_) {
            const auto &topo = mixed_elements_[element];
            double local = 0.0;
            for (std::size_t i = 0; i < topo.arity; ++i) {
                const double left = left_p1_nodal_values[static_cast<std::size_t>(topo.node_ids[i])];
                for (std::size_t j = 0; j < topo.arity; ++j) {
                    const double right = right_p1_nodal_values[static_cast<std::size_t>(topo.node_ids[j])];
                    local += topo.mass_matrix_m3[i * topo.arity + j] * left * right;
                }
            }
            result += ms_.values[element] * local;
        } else {
            double local = 0.0;
            for (std::size_t i = 0; i < 4; ++i) {
                const double left = left_p1_nodal_values[
                    static_cast<std::size_t>(elements_[element].node_ids[i])];
                for (std::size_t j = 0; j < 4; ++j) {
                    const double right = right_p1_nodal_values[
                        static_cast<std::size_t>(elements_[element].node_ids[j])];
                    local += (i == j ? 2.0 : 1.0) * left * right;
                }
            }
            result += ms_.values[element] * elements_[element].volume_m3 * local / 20.0;
        }
    }
    return result;
}

double P1TetrahedralMaterialRealization::ms_weighted_aos3_mass_bilinear(
    const std::vector<double> &left_aos3_nodal_values,
    const std::vector<double> &right_aos3_nodal_values) const
{
    return ms_weighted_aos3_mass_bilinear_termwise(
        left_aos3_nodal_values, right_aos3_nodal_values).value;
}

Aos3MassBilinearTermwiseResult
P1TetrahedralMaterialRealization::ms_weighted_aos3_mass_bilinear_termwise(
    const std::vector<double> &left_aos3_nodal_values,
    const std::vector<double> &right_aos3_nodal_values) const
{
    if (ms_.location != MaterialCoefficientLocation::element_dg0) {
        throw std::logic_error("exact M_Ms primitive is available only for element_dg0 Ms");
    }
    require_aos3_extent(left_aos3_nodal_values, node_count_, "left AOS-3 nodal values");
    require_aos3_extent(right_aos3_nodal_values, node_count_, "right AOS-3 nodal values");
    Aos3MassBilinearTermwiseResult result;
    for (const std::size_t element : active_element_ordinals_) {
        if (is_mixed_) {
            const auto &topo = mixed_elements_[element];
            const double element_ms = ms_.values[element];
            for (std::size_t i = 0; i < topo.arity; ++i) {
                const std::size_t left_base = static_cast<std::size_t>(topo.node_ids[i]) * 3u;
                for (std::size_t j = 0; j < topo.arity; ++j) {
                    const std::size_t right_base = static_cast<std::size_t>(topo.node_ids[j]) * 3u;
                    const double pair_weight = element_ms * topo.mass_matrix_m3[i * topo.arity + j];
                    for (std::size_t component = 0; component < 3u; ++component) {
                        const double term = pair_weight *
                            left_aos3_nodal_values[left_base + component] *
                            right_aos3_nodal_values[right_base + component];
                        result.value += term;
                        result.absolute_term_sum += std::abs(term);
                        ++result.scalar_term_count;
                    }
                }
            }
        } else {
            const double element_weight =
                ms_.values[element] * elements_[element].volume_m3 / 20.0;
            for (std::size_t i = 0; i < 4; ++i) {
                const std::size_t left_base = static_cast<std::size_t>(elements_[element].node_ids[i]) * 3u;
                for (std::size_t j = 0; j < 4; ++j) {
                    const std::size_t right_base = static_cast<std::size_t>(elements_[element].node_ids[j]) * 3u;
                    const double pair_weight = element_weight * (i == j ? 2.0 : 1.0);
                    for (std::size_t component = 0; component < 3u; ++component) {
                        const double term = pair_weight *
                            left_aos3_nodal_values[left_base + component] *
                            right_aos3_nodal_values[right_base + component];
                        result.value += term;
                        result.absolute_term_sum += std::abs(term);
                        ++result.scalar_term_count;
                    }
                }
            }
        }
    }
    return result;
}

MsWeightedAos3AverageReduction
P1TetrahedralMaterialRealization::ms_weighted_aos3_average_reduction(
    const std::vector<double> &aos3_nodal_values) const
{
    return reduce_ms_weighted_aos3_average(aos3_nodal_values, nullptr, nullptr);
}

MsWeightedAos3AverageReduction
P1TetrahedralMaterialRealization::ms_weighted_aos3_average_reduction_for_node_set(
    const std::vector<double> &aos3_nodal_values,
    const std::vector<std::uint8_t> &node_member_mask) const
{
    if (node_member_mask.size() != node_count_) {
        throw std::invalid_argument(
            "node-set membership mask has length " +
            std::to_string(node_member_mask.size()) +
            " but expected node_count=" + std::to_string(node_count_));
    }
    return reduce_ms_weighted_aos3_average(aos3_nodal_values, &node_member_mask, nullptr);
}

MsWeightedAos3AverageReduction
P1TetrahedralMaterialRealization::ms_weighted_aos3_average_reduction_for_element_set(
    const std::vector<double> &aos3_nodal_values,
    std::vector<std::size_t> element_ordinals) const
{
    for (const std::size_t element : element_ordinals) {
        if (element >= element_count()) {
            throw std::invalid_argument(
                "element-set membership contains an element outside element_count=" +
                std::to_string(element_count()));
        }
    }
    std::sort(element_ordinals.begin(), element_ordinals.end());
    element_ordinals.erase(
        std::unique(element_ordinals.begin(), element_ordinals.end()),
        element_ordinals.end());
    return reduce_ms_weighted_aos3_average(aos3_nodal_values, nullptr, &element_ordinals);
}

MsWeightedAos3AverageReduction
P1TetrahedralMaterialRealization::reduce_ms_weighted_aos3_average(
    const std::vector<double> &aos3_nodal_values,
    const std::vector<std::uint8_t> *node_member_mask,
    const std::vector<std::size_t> *element_ordinals) const
{
    if (ms_.location != MaterialCoefficientLocation::element_dg0) {
        throw std::logic_error(
            "Ms-weighted average reduction is available only for element_dg0 Ms");
    }
    const std::size_t expected = node_count_ * 3u;
    if (aos3_nodal_values.size() != expected) {
        throw std::invalid_argument(
            "AOS-3 nodal values have length " +
            std::to_string(aos3_nodal_values.size()) +
            " but expected 3 * node_count=" + std::to_string(expected));
    }

    MsWeightedAos3AverageReduction result;
    const auto accumulate_element = [&](const std::size_t element) {
        if (is_mixed_) {
            const auto &topo = mixed_elements_[element];
            if (node_member_mask != nullptr) {
                bool inside = true;
                for (std::size_t a = 0; a < topo.arity; ++a) {
                    inside = inside && (*node_member_mask)[static_cast<std::size_t>(topo.node_ids[a])] != 0u;
                }
                if (!inside) {
                    return;
                }
            }
            const double element_ms = ms_.values[element];
            result.denominator += element_ms * topo.volume_m3;
            for (std::size_t a = 0; a < topo.arity; ++a) {
                const std::size_t base = static_cast<std::size_t>(topo.node_ids[a]) * 3u;
                const double nodal_weight = element_ms * topo.nodal_volumes_m3[a];
                for (std::size_t component = 0; component < 3u; ++component) {
                    const double value = aos3_nodal_values[base + component];
                    if (!std::isfinite(value)) {
                        throw std::invalid_argument(
                            "AOS-3 nodal values contain NaN/Inf at value " +
                            std::to_string(base + component));
                    }
                    result.weighted_component_integrals[component] += nodal_weight * value;
                }
            }
            return;
        }
        if (node_member_mask != nullptr) {
            bool inside = true;
            for (const std::uint64_t node : elements_[element].node_ids) {
                inside = inside &&
                    (*node_member_mask)[static_cast<std::size_t>(node)] != 0u;
            }
            if (!inside) {
                return;
            }
        }
        const double element_weight =
            ms_.values[element] * elements_[element].volume_m3;
        result.denominator += element_weight;
        const double nodal_weight = element_weight / 4.0;
        for (const std::uint64_t node : elements_[element].node_ids) {
            const std::size_t base = static_cast<std::size_t>(node) * 3u;
            for (std::size_t component = 0; component < 3u; ++component) {
                const double value = aos3_nodal_values[base + component];
                if (!std::isfinite(value)) {
                    throw std::invalid_argument(
                        "AOS-3 nodal values contain NaN/Inf at value " +
                        std::to_string(base + component));
                }
                result.weighted_component_integrals[component] +=
                    nodal_weight * value;
            }
        }
    };
    if (element_ordinals != nullptr) {
        for (const std::size_t element : *element_ordinals) {
            const bool active = active_element_ordinals_sorted_
                ? std::binary_search(
                    active_element_ordinals_.begin(), active_element_ordinals_.end(), element)
                : std::find(
                    active_element_ordinals_.begin(), active_element_ordinals_.end(), element) !=
                    active_element_ordinals_.end();
            if (active) {
                accumulate_element(element);
            }
        }
    } else {
        for (const std::size_t element : active_element_ordinals_) {
            accumulate_element(element);
        }
    }
    return result;
}

std::uint64_t P1TetrahedralMaterialRealization::material_realization_hash() const noexcept {
    return material_realization_hash_;
}

ElementQuadratureMaterial::ElementQuadratureMaterial(
    std::size_t node_count,
    std::vector<P1TetrahedronMaterialTopology> elements,
    std::vector<double> ms_a_per_m,
    std::vector<double> a_j_per_m)
    : node_count_(node_count),
      elements_(std::move(elements)),
      ms_a_per_m_(std::move(ms_a_per_m)),
      a_j_per_m_(std::move(a_j_per_m))
{
    if (elements_.size() != ms_a_per_m_.size() || elements_.size() != a_j_per_m_.size()) {
        throw std::invalid_argument("DG0 material arrays must have one value per ordered tetrahedron");
    }
    if (elements_.empty()) {
        throw std::invalid_argument("element-quadrature material requires at least one P1 tetrahedron");
    }

    std::uint64_t digest = kFnvOffsetBasis;
    hash_u64(digest, kElementMapContractVersion);
    hash_u64(digest, static_cast<std::uint64_t>(node_count_));
    hash_u64(digest, static_cast<std::uint64_t>(elements_.size()));
    for (std::size_t element = 0; element < elements_.size(); ++element) {
        const P1TetrahedronMaterialTopology &topology = elements_[element];
        if (!std::isfinite(topology.volume_m3) || topology.volume_m3 <= 0.0) {
            throw std::invalid_argument(
                "P1 tetrahedron has non-positive/non-finite volume at element " +
                std::to_string(element));
        }
        if (!std::isfinite(ms_a_per_m_[element]) || ms_a_per_m_[element] <= 0.0) {
            throw std::invalid_argument(
                "DG0 Ms must be finite and > 0 at element " + std::to_string(element));
        }
        if (!std::isfinite(a_j_per_m_[element]) || a_j_per_m_[element] < 0.0) {
            throw std::invalid_argument(
                "DG0 A must be finite and >= 0 at element " + std::to_string(element));
        }
        // The physical contract identifies both IEEE-754 zero signs as A=0.
        if (a_j_per_m_[element] == 0.0) {
            a_j_per_m_[element] = 0.0;
        }
        hash_u64(digest, static_cast<std::uint64_t>(element));
        for (std::size_t local_node = 0; local_node < topology.node_ids.size(); ++local_node) {
            const std::uint64_t node = topology.node_ids[local_node];
            if (node >= node_count_) {
                throw std::invalid_argument(
                    "P1 tetrahedron references node outside node_count at element " +
                    std::to_string(element));
            }
            for (std::size_t prior_node = 0; prior_node < local_node; ++prior_node) {
                if (node == topology.node_ids[prior_node]) {
                    throw std::invalid_argument(
                        "P1 tetrahedron has duplicate node ID at element " +
                        std::to_string(element));
                }
            }
            hash_u64(digest, node);
        }
        hash_double(digest, topology.volume_m3);
        hash_double(digest, ms_a_per_m_[element]);
        hash_double(digest, a_j_per_m_[element]);
    }
    element_map_hash_ = digest;
}

std::size_t ElementQuadratureMaterial::node_count() const noexcept {
    return node_count_;
}

std::size_t ElementQuadratureMaterial::element_count() const noexcept {
    return elements_.size();
}

const P1TetrahedronMaterialTopology &ElementQuadratureMaterial::element_topology(
    std::size_t element_ordinal) const
{
    return elements_.at(element_ordinal);
}

double ElementQuadratureMaterial::ms_a_per_m(std::size_t element_ordinal) const {
    return ms_a_per_m_.at(element_ordinal);
}

double ElementQuadratureMaterial::a_j_per_m(std::size_t element_ordinal) const {
    return a_j_per_m_.at(element_ordinal);
}

double ElementQuadratureMaterial::integrate_ms_p1(
    const std::vector<double> &p1_nodal_values) const
{
    require_p1_extent(p1_nodal_values, node_count_, "P1 nodal values");
    double integral = 0.0;
    for (std::size_t element = 0; element < elements_.size(); ++element) {
        double node_sum = 0.0;
        for (const std::uint64_t node : elements_[element].node_ids) {
            node_sum += p1_nodal_values[static_cast<std::size_t>(node)];
        }
        integral += ms_a_per_m_[element] * elements_[element].volume_m3 * node_sum / 4.0;
    }
    return integral;
}

double ElementQuadratureMaterial::ms_weighted_mass_bilinear(
    const std::vector<double> &left_p1_nodal_values,
    const std::vector<double> &right_p1_nodal_values) const
{
    require_p1_extent(left_p1_nodal_values, node_count_, "left P1 nodal values");
    require_p1_extent(right_p1_nodal_values, node_count_, "right P1 nodal values");
    double result = 0.0;
    for (std::size_t element = 0; element < elements_.size(); ++element) {
        double local = 0.0;
        for (std::size_t i = 0; i < 4; ++i) {
            const double left = left_p1_nodal_values[
                static_cast<std::size_t>(elements_[element].node_ids[i])];
            for (std::size_t j = 0; j < 4; ++j) {
                const double right = right_p1_nodal_values[
                    static_cast<std::size_t>(elements_[element].node_ids[j])];
                local += (i == j ? 2.0 : 1.0) * left * right;
            }
        }
        result += ms_a_per_m_[element] * elements_[element].volume_m3 * local / 20.0;
    }
    return result;
}

double ElementQuadratureMaterial::ms_weighted_aos3_mass_bilinear(
    const std::vector<double> &left_aos3_nodal_values,
    const std::vector<double> &right_aos3_nodal_values) const
{
    require_aos3_extent(left_aos3_nodal_values, node_count_, "left AOS-3 nodal values");
    require_aos3_extent(right_aos3_nodal_values, node_count_, "right AOS-3 nodal values");
    double result = 0.0;
    for (std::size_t element = 0; element < elements_.size(); ++element) {
        double local = 0.0;
        for (std::size_t i = 0; i < 4; ++i) {
            const std::size_t left_base =
                static_cast<std::size_t>(elements_[element].node_ids[i]) * 3u;
            for (std::size_t j = 0; j < 4; ++j) {
                const std::size_t right_base =
                    static_cast<std::size_t>(elements_[element].node_ids[j]) * 3u;
                const double dot =
                    left_aos3_nodal_values[left_base + 0u] * right_aos3_nodal_values[right_base + 0u] +
                    left_aos3_nodal_values[left_base + 1u] * right_aos3_nodal_values[right_base + 1u] +
                    left_aos3_nodal_values[left_base + 2u] * right_aos3_nodal_values[right_base + 2u];
                local += (i == j ? 2.0 : 1.0) * dot;
            }
        }
        result += ms_a_per_m_[element] * elements_[element].volume_m3 * local / 20.0;
    }
    return result;
}

std::uint64_t ElementQuadratureMaterial::element_map_hash() const noexcept {
    return element_map_hash_;
}

} // namespace fullmag::fem
