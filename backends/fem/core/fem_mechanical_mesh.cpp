/*
 * Mechanical SubMesh extraction, FaceKey boundary reconstruction, Audit #2 §2
 * non-conforming touching-interface detection, connected-component BFS,
 * M_s-orthonormal RBM bases, and 3-2-1 Q_s-rotated isostatic pin selection.
 */

#include "core/fem_mechanical_mesh.hpp"
#if FULLMAG_HAS_MFEM_STACK && defined(MFEM_USE_MPI)
#include "cpu/mfem/runtime/mpi_init.hpp"
#endif

#if defined(FULLMAG_FEM_HAS_PARMETIS) && FULLMAG_FEM_HAS_PARMETIS
#include <parmetis.h>
#endif

#include <algorithm>
#include <cmath>
#include <cstring>
#include <limits>
#include <numeric>
#include <queue>
#include <unordered_set>

namespace fullmag::fem {
std::vector<RigidModeCoefficients> rigid_constraint_kernel(
    int modes, const std::vector<RigidModeCoefficients> &rows)
{
    // At most six normalized rigid coordinates. Work directly on C so the
    // angular resolution of a roller is not lost by squaring a singular value.
    std::array<RigidModeCoefficients,6> orthogonal{};
    int rank = 0;
    auto length = [modes](const RigidModeCoefficients &x) {
        double n = 0.0;
        for (int j=0; j<modes; ++j) n = std::hypot(n, x[j]);
        return n;
    };
    auto append_pivot = [&](const std::vector<RigidModeCoefficients> &candidates, double tol) {
        RigidModeCoefficients pivot{};
        double best = 0.0;
        for (auto v : candidates) {
            for (int pass=0; pass<2; ++pass) for (int k=0; k<rank; ++k) {
                const auto &q = orthogonal[k];
                const double d = std::inner_product(v.begin(), v.begin()+modes, q.begin(), 0.0);
                for (int j=0; j<modes; ++j) v[j] -= d*q[j];
            }
            const double n = length(v);
            if (n > best) { best = n; pivot = v; }
        }
        if (!(best > tol)) return false;
        for (int j=0; j<modes; ++j) orthogonal[rank][j] = pivot[j]/best;
        ++rank;
        return true;
    };
    double scale = 0.0;
    for (const auto &row : rows) scale = std::max(scale, length(row));
    const double eps = 128.0*std::numeric_limits<double>::epsilon();
    while (rank < modes && append_pivot(rows, eps*scale)) {}
    const int constrained = rank;

    // Project the coordinate axes onto the complement, selecting the largest residual each time.
    std::vector<RigidModeCoefficients> axes(modes);
    for (int j=0; j<modes; ++j) axes[j][j] = 1.0;
    while (rank < modes && append_pivot(axes, eps)) {}
    return {orthogonal.begin()+constrained, orthogonal.begin()+rank};
}

namespace {

inline double dot3(const Vec3 &a, const Vec3 &b) noexcept {
    return a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
}

inline Vec3 sub3(const Vec3 &a, const Vec3 &b) noexcept {
    return {a[0] - b[0], a[1] - b[1], a[2] - b[2]};
}

inline Vec3 cross3(const Vec3 &a, const Vec3 &b) noexcept {
    return {
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    };
}

inline double norm3(const Vec3 &a) noexcept {
    return std::sqrt(dot3(a, a));
}

constexpr Vec3 kCardinalNormals[6] = {
    {-1.0, 0.0, 0.0},
    {1.0, 0.0, 0.0},
    {0.0, -1.0, 0.0},
    {0.0, 1.0, 0.0},
    {0.0, 0.0, -1.0},
    {0.0, 0.0, 1.0},
};

struct FacetBounds {
    Vec3 bmin, bmax;

    bool overlaps(const FacetBounds &other, double tol) const {
        for (int d = 0; d < 3; ++d) {
            if (bmax[d] + tol < other.bmin[d] || other.bmax[d] + tol < bmin[d]) return false;
        }
        return true;
    }
};

struct FacetGeometry : FacetBounds {
    std::vector<Vec3> pts;
};

// Each query retains the original facet IDs for the oriented polygon test.
class FacetBoundsTree {
    struct Node {
        FacetBounds box;
        size_t begin, end;
        size_t left = 0, right = 0;
    };

    const std::vector<FacetGeometry> &facets_;
    std::vector<size_t> order_;
    std::vector<Node> nodes_;

    size_t build(size_t begin, size_t end) {
        FacetBounds box = facets_[order_[begin]];
        for (size_t i = begin + 1; i < end; ++i) {
            const auto &face = facets_[order_[i]];
            for (int d = 0; d < 3; ++d) {
                box.bmin[d] = std::min(box.bmin[d], face.bmin[d]);
                box.bmax[d] = std::max(box.bmax[d], face.bmax[d]);
            }
        }
        const size_t id = nodes_.size();
        nodes_.push_back({box, begin, end});
        if (end - begin <= 8) return id;
        int axis = 0;
        for (int d = 1; d < 3; ++d) {
            if (box.bmax[d] - box.bmin[d] > box.bmax[axis] - box.bmin[axis]) axis = d;
        }
        const size_t mid = begin + (end - begin) / 2;
        std::nth_element(order_.begin() + begin, order_.begin() + mid, order_.begin() + end,
            [&](size_t i, size_t j) {
                const auto &a = facets_[i], &b = facets_[j];
                return 0.5 * a.bmin[axis] + 0.5 * a.bmax[axis] < 0.5 * b.bmin[axis] + 0.5 * b.bmax[axis];
            });
        const size_t left = build(begin, mid);
        const size_t right = build(mid, end);
        nodes_[id].left = left;
        nodes_[id].right = right;
        return id;
    }

    void collect(size_t node_id, size_t i, double tol, std::vector<size_t> &matches) const {
        const Node &node = nodes_[node_id];
        if (!node.box.overlaps(facets_[i], tol)) return;
        if (node.left != 0) {
            collect(node.left, i, tol, matches);
            collect(node.right, i, tol, matches);
            return;
        }
        for (size_t k = node.begin; k < node.end; ++k) {
            const size_t j = order_[k];
            if (j > i && facets_[j].overlaps(facets_[i], tol)) matches.push_back(j);
        }
    }

public:
    explicit FacetBoundsTree(const std::vector<FacetGeometry> &facets)
        : facets_(facets), order_(facets.size()) {
        std::iota(order_.begin(), order_.end(), size_t{0});
        if (!order_.empty()) build(0, order_.size());
    }

    void candidates(size_t i, double tol, std::vector<size_t> &matches) const {
        matches.clear();
        collect(0, i, tol, matches);
    }
};

// 2D Sutherland-Hodgman convex polygon clipping for Audit #2 §2 non-conforming overlap check.
struct Pt2 {
    double x = 0.0;
    double y = 0.0;
};

double polygon_signed_area_2d(const std::vector<Pt2> &poly) {
    if (poly.size() < 3u) {
        return 0.0;
    }
    double sum = 0.0;
    for (size_t i = 0; i < poly.size(); ++i) {
        const Pt2 &a = poly[i];
        const Pt2 &b = poly[(i + 1u) % poly.size()];
        sum += a.x * b.y - b.x * a.y;
    }
    return 0.5 * sum;
}

std::vector<Pt2> ensure_ccw_2d(std::vector<Pt2> poly) {
    if (polygon_signed_area_2d(poly) < 0.0) {
        std::reverse(poly.begin(), poly.end());
    }
    return poly;
}

std::vector<Pt2> clip_polygon_convex_2d(
    const std::vector<Pt2> &subject_in,
    const std::vector<Pt2> &clip_in)
{
    std::vector<Pt2> output = ensure_ccw_2d(subject_in);
    const std::vector<Pt2> clip = ensure_ccw_2d(clip_in);
    if (output.size() < 3u || clip.size() < 3u) {
        return {};
    }
    for (size_t e = 0; e < clip.size(); ++e) {
        const Pt2 &a = clip[e];
        const Pt2 &b = clip[(e + 1u) % clip.size()];
        const double ex = b.x - a.x;
        const double ey = b.y - a.y;
        const auto side = [&](const Pt2 &p) -> double {
            const double lhs = ex * (p.y - a.y);
            const double rhs = ey * (p.x - a.x);
            const double roundoff = 16.0 * std::numeric_limits<double>::epsilon() *
                                    (std::abs(lhs) + std::abs(rhs));
            return std::abs(lhs - rhs) <= roundoff ? 0.0 : lhs - rhs;
        };
        std::vector<Pt2> input = std::move(output);
        output.clear();
        if (input.empty()) {
            break;
        }
        Pt2 s = input.back();
        double s_val = side(s);
        for (const Pt2 &p : input) {
            const double p_val = side(p);
            const bool p_in = p_val >= 0.0;
            const bool s_in = s_val >= 0.0;
            if (p_in != s_in) {
                const double t = s_val / (s_val - p_val);
                output.push_back({s.x + t * (p.x - s.x), s.y + t * (p.y - s.y)});
            }
            if (p_in) output.push_back(p);
            s = p;
            s_val = p_val;
        }
    }
    return output;
}

// Compute small dense symmetric eigendecomposition (size <= 6) via Jacobi rotations.
void symmetric_eigen_small(
    int n,
    std::vector<double> &a_row_major,
    std::vector<double> &evals,
    std::vector<double> &evecs_col_major)
{
    evals.assign(static_cast<size_t>(n), 0.0);
    evecs_col_major.assign(static_cast<size_t>(n * n), 0.0);
    for (int i = 0; i < n; ++i) {
        evecs_col_major[static_cast<size_t>(i * n + i)] = 1.0;
    }
    double scale = 0.0;
    for (double entry : a_row_major) scale = std::max(scale, std::abs(entry));
    for (int sweep = 0; n > 1 && sweep < 80; ++sweep) {
        double max_off = 0.0;
        int p = 0;
        int q = 1;
        for (int i = 0; i < n; ++i) {
            for (int j = i + 1; j < n; ++j) {
                const double v = std::abs(a_row_major[static_cast<size_t>(i * n + j)]);
                if (v > max_off) {
                    max_off = v;
                    p = i;
                    q = j;
                }
            }
        }
        if (max_off <= 5e-16 * scale) {
            break;
        }
        const double app = a_row_major[static_cast<size_t>(p * n + p)];
        const double aqq = a_row_major[static_cast<size_t>(q * n + q)];
        const double apq = a_row_major[static_cast<size_t>(p * n + q)];
        const double diff = aqq - app;
        double t = 0.0;
        if (std::abs(apq) < 1e-30 * std::abs(diff)) {
            t = apq / diff;
        } else {
            const double phi = diff / (2.0 * apq);
            t = 1.0 / (std::abs(phi) + std::sqrt(phi * phi + 1.0));
            if (phi < 0.0) {
                t = -t;
            }
        }
        const double c = 1.0 / std::sqrt(1.0 + t * t);
        const double s = t * c;
        const double tau = s / (1.0 + c);
        const double h = t * apq;
        a_row_major[static_cast<size_t>(p * n + p)] -= h;
        a_row_major[static_cast<size_t>(q * n + q)] += h;
        a_row_major[static_cast<size_t>(p * n + q)] = 0.0;
        a_row_major[static_cast<size_t>(q * n + p)] = 0.0;
        for (int r = 0; r < n; ++r) {
            if (r == p || r == q) {
                continue;
            }
            const double arp = a_row_major[static_cast<size_t>(r * n + p)];
            const double arq = a_row_major[static_cast<size_t>(r * n + q)];
            const double nrp = arp - s * (arq + tau * arp);
            const double nrq = arq + s * (arp - tau * arq);
            a_row_major[static_cast<size_t>(r * n + p)] = nrp;
            a_row_major[static_cast<size_t>(p * n + r)] = nrp;
            a_row_major[static_cast<size_t>(r * n + q)] = nrq;
            a_row_major[static_cast<size_t>(q * n + r)] = nrq;
        }
        for (int r = 0; r < n; ++r) {
            const double vrp = evecs_col_major[static_cast<size_t>(p * n + r)];
            const double vrq = evecs_col_major[static_cast<size_t>(q * n + r)];
            evecs_col_major[static_cast<size_t>(p * n + r)] = vrp - s * (vrq + tau * vrp);
            evecs_col_major[static_cast<size_t>(q * n + r)] = vrq + s * (vrp - tau * vrq);
        }
    }
    for (int i = 0; i < n; ++i) {
        evals[static_cast<size_t>(i)] = a_row_major[static_cast<size_t>(i * n + i)];
    }
}

} // namespace

bool parse_schoenberg_interface_abi(
    const fullmag_fem_schoenberg_interface_v1 &desc,
    SchoenbergInterfaceSpec &out_spec,
    std::string &error)
{
    error.clear();
    out_spec = {};
    if (desc.cell_marker_a == 0u || desc.cell_marker_b == 0u) {
        error = "schoenberg_interface_invalid_markers: cell_marker_a and cell_marker_b must be non-zero";
        return false;
    }
    if (desc.cell_marker_a == desc.cell_marker_b) {
        error = "schoenberg_interface_invalid_markers: cell_marker_a and cell_marker_b must differ";
        return false;
    }
    auto check_finite_arr = [&](const double *p, int n, const char *name) -> bool {
        for (int i = 0; i < n; ++i) {
            if (!std::isfinite(p[i])) {
                error = std::string("schoenberg_interface_non_finite: ") + name + " contains non-finite value";
                return false;
            }
        }
        return true;
    };
    if (!check_finite_arr(desc.normal_lab, 3, "normal_lab") ||
        !check_finite_arr(desc.tangent1_lab, 3, "tangent1_lab") ||
        !check_finite_arr(desc.tangent2_lab, 3, "tangent2_lab") ||
        !check_finite_arr(desc.k_principal_pa_per_m, 3, "k_principal_pa_per_m") ||
        !check_finite_arr(desc.d_principal_pa_s_per_m, 3, "d_principal_pa_s_per_m") ||
        !check_finite_arr(desc.k_lab_upper6_pa_per_m, 6, "k_lab_upper6_pa_per_m") ||
        !check_finite_arr(desc.d_lab_upper6_pa_s_per_m, 6, "d_lab_upper6_pa_s_per_m")) {
        return false;
    }

    auto upper6_to_mat3 = [](const double u[6]) -> Mat3 {
        return {{
            {u[0], u[1], u[2]},
            {u[1], u[3], u[4]},
            {u[2], u[4], u[5]},
        }};
    };
    auto max_abs_arr = [](const double *p, int n) -> double {
        double m = 0.0;
        for (int i = 0; i < n; ++i) m = std::max(m, std::abs(p[i]));
        return m;
    };
    auto build_from_principal = [&](const double vals[3]) -> Mat3 {
        Vec3 e[3] = {
            {desc.normal_lab[0], desc.normal_lab[1], desc.normal_lab[2]},
            {desc.tangent1_lab[0], desc.tangent1_lab[1], desc.tangent1_lab[2]},
            {desc.tangent2_lab[0], desc.tangent2_lab[1], desc.tangent2_lab[2]},
        };
        for (int a = 0; a < 3; ++a) {
            const double ln = norm3(e[a]);
            if (ln > 1e-12) {
                e[a] = {e[a][0] / ln, e[a][1] / ln, e[a][2] / ln};
            }
        }
        Mat3 out{};
        for (int a = 0; a < 3; ++a) {
            for (int i = 0; i < 3; ++i) {
                for (int j = 0; j < 3; ++j) {
                    out[static_cast<size_t>(i)][static_cast<size_t>(j)] +=
                        vals[a] * e[a][static_cast<size_t>(i)] * e[a][static_cast<size_t>(j)];
                }
            }
        }
        return out;
    };

    out_spec.cell_marker_a = desc.cell_marker_a;
    out_spec.cell_marker_b = desc.cell_marker_b;
    out_spec.interface_facet_marker = desc.interface_facet_marker;
    Vec3 n_lab{desc.normal_lab[0], desc.normal_lab[1], desc.normal_lab[2]};
    const double n_norm = norm3(n_lab);
    out_spec.normal_lab = (n_norm > 1e-12)
        ? Vec3{n_lab[0] / n_norm, n_lab[1] / n_norm, n_lab[2] / n_norm}
        : Vec3{0.0, 0.0, 1.0};

    out_spec.k_lab_pa_per_m = (max_abs_arr(desc.k_lab_upper6_pa_per_m, 6) > 0.0)
        ? upper6_to_mat3(desc.k_lab_upper6_pa_per_m)
        : build_from_principal(desc.k_principal_pa_per_m);

    out_spec.d_lab_pa_s_per_m = (max_abs_arr(desc.d_lab_upper6_pa_s_per_m, 6) > 0.0)
        ? upper6_to_mat3(desc.d_lab_upper6_pa_s_per_m)
        : build_from_principal(desc.d_principal_pa_s_per_m);

    auto check_psd = [&](const Mat3 &M, bool require_positive, const char *name, bool &out_nonzero) -> bool {
        std::vector<double> a(9u, 0.0);
        double max_entry = 0.0;
        for (int i = 0; i < 3; ++i) {
            for (int j = 0; j < 3; ++j) {
                const double v = 0.5 * (M[i][j] + M[j][i]);
                a[static_cast<size_t>(i * 3 + j)] = v;
                max_entry = std::max(max_entry, std::abs(v));
            }
        }
        out_nonzero = (max_entry > 0.0);
        if (!out_nonzero) {
            if (require_positive) {
                error = std::string("schoenberg_interface_non_positive: ") + name + " must be positive-definite";
                return false;
            }
            return true;
        }
        std::vector<double> evals, evecs;
        symmetric_eigen_small(3, a, evals, evecs);
        double lmin = evals[0], lmax = evals[0];
        for (double ev : evals) {
            if (!std::isfinite(ev)) {
                error = std::string("schoenberg_interface_non_finite: ") + name + " has non-finite eigenvalue";
                return false;
            }
            lmin = std::min(lmin, ev);
            lmax = std::max(lmax, ev);
        }
        if (lmin < -1e-12 * std::max(1.0, lmax)) {
            error = std::string("schoenberg_interface_indefinite: ") + name + " must be symmetric positive-semidefinite";
            return false;
        }
        if (require_positive && !(lmax > 0.0)) {
            error = std::string("schoenberg_interface_non_positive: ") + name + " must have positive stiffness";
            return false;
        }
        return true;
    };

    bool k_nonzero = false;
    bool d_nonzero = false;
    if (!check_psd(out_spec.k_lab_pa_per_m, true, "K_if", k_nonzero) ||
        !check_psd(out_spec.d_lab_pa_s_per_m, false, "D_if", d_nonzero)) {
        return false;
    }
    out_spec.has_damping = d_nonzero;
    return true;
}

bool MechanicalSubMeshSpace::build_from_parent(
    const FemMeshRuntimeState &parent_state,
    const std::vector<uint32_t> &mech_region_markers,
    const std::set<uint32_t> &fm_region_markers,
    int displacement_fe_order,
    std::string &error,
    const std::vector<SchoenbergInterfaceSpec> &interfaces)
{
    error.clear();
#if !FULLMAG_HAS_MFEM_STACK
    (void)parent_state;
    (void)mech_region_markers;
    (void)fm_region_markers;
    (void)displacement_fe_order;
    (void)interfaces;
    error = "MechanicalSubMeshSpace requires MFEM stack";
    return false;
#else
    if (displacement_fe_order < 1 || displacement_fe_order > 2) {
        error = "MechanicalSubMeshSpace supports displacement_fe_order in {1, 2}";
        return false;
    }
    if (parent_state.n_nodes == 0u || parent_state.n_elements == 0u) {
        error = "MechanicalSubMeshSpace requires a non-empty parent mesh";
        return false;
    }
    if (mech_region_markers.empty()) {
        error = "MechanicalSubMeshSpace requires at least one mechanical region marker";
        return false;
    }

    fe_order = displacement_fe_order;
    n_parent_vertices = parent_state.n_nodes;
    n_parent_elements = parent_state.n_elements;

    std::set<uint32_t> mech_marker_set;
    uint32_t max_marker = 0u;
    for (uint32_t m : mech_region_markers) {
        if (m == 0u) {
            error = "MechanicalSubMeshSpace: marker 0 is reserved for air and cannot be mechanical";
            return false;
        }
        mech_marker_set.insert(m);
        max_marker = std::max(max_marker, m);
    }
    parent_air_attribute = static_cast<int>(max_marker + 1u);

    // 1. Build parent MFEM Mesh preserving exact region attributes for mechanical cells
    //    and assigning parent_air_attribute to all air / non-mechanical cells.
    auto parent = std::make_unique<mfem::Mesh>(
        3,
        static_cast<int>(parent_state.n_nodes),
        static_cast<int>(parent_state.n_elements),
        0,
        3);

    for (uint32_t v = 0; v < parent_state.n_nodes; ++v) {
        const double coords[3] = {
            parent_state.nodes_xyz[3u * v + 0u],
            parent_state.nodes_xyz[3u * v + 1u],
            parent_state.nodes_xyz[3u * v + 2u],
        };
        parent->AddVertex(coords);
    }

    std::vector<uint8_t> parent_vertex_in_mech(parent_state.n_nodes, 0u);
    std::vector<uint8_t> parent_vertex_in_fm(parent_state.n_nodes, 0u);
    size_t expected_mech_elements = 0u;
    magnetic_only_parent_elements.clear();

    for (uint32_t e = 0; e < parent_state.n_elements; ++e) {
        const uint32_t marker = (e < parent_state.cell_markers.size())
            ? parent_state.cell_markers[e]
            : 1u;
        const bool is_mech = (mech_marker_set.find(marker) != mech_marker_set.end());
        const bool is_fm = is_mech && (fm_region_markers.empty()
            ? (marker != 0u)
            : (fm_region_markers.find(marker) != fm_region_markers.end()));
        const int attr = is_mech ? static_cast<int>(marker) : parent_air_attribute;
        if (!is_mech) {
            const bool parent_magnetic = e < parent_state.magnetic_element_mask.size()
                ? parent_state.magnetic_element_mask[e] != 0u
                : marker != 0u && !parent_state.non_magnetic_solid_markers.count(marker);
            if (parent_magnetic) magnetic_only_parent_elements.push_back(e);
        }

        const uint32_t start = parent_state.cell_offsets[e];
        const uint32_t end = parent_state.cell_offsets[e + 1u];
        const uint32_t type = parent_state.cell_types[e];

        if (is_mech) {
            if (type == FULLMAG_FEM_CELL_PYRAMID5) {
                error =
                    "MechanicalSubMeshSpace: air-transition Pyramid5 element cannot carry a mechanical region marker";
                return false;
            }
            ++expected_mech_elements;
            for (uint32_t c = start; c < end; ++c) {
                const uint32_t vid = parent_state.cell_nodes[c];
                parent_vertex_in_mech[vid] = 1u;
                if (is_fm) {
                    parent_vertex_in_fm[vid] = 1u;
                }
            }
        }

        int v_buf[8] = {};
        const uint32_t arity = end - start;
        if (arity > 8u) {
            error = "MechanicalSubMeshSpace: unsupported cell arity > 8";
            return false;
        }
        for (uint32_t k = 0; k < arity; ++k) {
            v_buf[k] = static_cast<int>(parent_state.cell_nodes[start + k]);
        }

        switch (type) {
            case FULLMAG_FEM_CELL_TET4:
                parent->AddTet(v_buf, attr);
                break;
            case FULLMAG_FEM_CELL_PRISM6:
                parent->AddWedge(v_buf, attr);
                break;
            case FULLMAG_FEM_CELL_PYRAMID5:
                parent->AddPyramid(v_buf, attr);
                break;
            case FULLMAG_FEM_CELL_HEX8:
                parent->AddHex(v_buf, attr);
                break;
            default:
                error = "MechanicalSubMeshSpace: unsupported parent cell type";
                return false;
        }
    }

    if (expected_mech_elements == 0u) {
        error = "MechanicalSubMeshSpace: parent mesh contains 0 mechanical elements";
        return false;
    }

    // Add exterior boundary facets from parent_state to parent mesh before finalize
    // (skipping MATERIAL_INTERFACE faces, mirroring mfem_mesh_builder.cpp:251!).
    struct ParentFacetMetadata {
        uint32_t role = FULLMAG_FEM_FACET_ROLE_EXTERIOR;
        uint32_t marker = 1u;
    };
    std::unordered_map<MechanicalFaceKey, ParentFacetMetadata, MechanicalFaceKeyHash>
        parent_facet_table;
    parent_facet_table.reserve(parent_state.facet_types.size());

    for (uint32_t f = 0; f < parent_state.facet_types.size(); ++f) {
        const uint32_t start = parent_state.facet_offsets[f];
        const uint32_t end = parent_state.facet_offsets[f + 1u];
        const uint8_t arity = static_cast<uint8_t>(end - start);
        if (arity != 3u && arity != 4u) {
            continue;
        }
        uint32_t fnodes[4] = {0u, 0u, 0u, 0u};
        for (uint8_t k = 0; k < arity; ++k) {
            fnodes[k] = parent_state.facet_nodes[start + k];
        }
        const uint32_t role = (f < parent_state.facet_roles.size())
            ? parent_state.facet_roles[f]
            : FULLMAG_FEM_FACET_ROLE_EXTERIOR;
        const uint32_t fmarker = (f < parent_state.facet_markers.size() && parent_state.facet_markers[f] != 0u)
            ? parent_state.facet_markers[f]
            : 1u;
        const MechanicalFaceKey fk = make_mechanical_face_key(fnodes, arity);
        parent_facet_table[fk] = {role, fmarker};

        if (role == FULLMAG_FEM_FACET_ROLE_EXTERIOR) {
            int bv[4] = {
                static_cast<int>(fnodes[0]),
                static_cast<int>(fnodes[1]),
                static_cast<int>(fnodes[2]),
                static_cast<int>(fnodes[3]),
            };
            if (arity == 3u) {
                parent->AddBdrTriangle(bv, static_cast<int>(fmarker));
            } else {
                parent->AddBdrQuad(bv, static_cast<int>(fmarker));
            }
        }
    }

    parent->FinalizeMesh(1, true);

    // 2. Extract mechanical SubMesh strictly over mech_marker_set via mfem::SubMesh::CreateFromDomain.
    mfem::Array<int> domain_attrs;
    domain_attrs.Reserve(static_cast<int>(mech_marker_set.size()));
    for (uint32_t m : mech_marker_set) {
        domain_attrs.Append(static_cast<int>(m));
    }

    owned_parent_mesh = std::move(parent);
    auto base_submesh = std::make_unique<mfem::SubMesh>(
        mfem::SubMesh::CreateFromDomain(*owned_parent_mesh, domain_attrs));

    unsplit_mech_vertex_count = static_cast<uint32_t>(base_submesh->GetNV());
    n_mech_vertices = unsplit_mech_vertex_count;
    n_mech_elements = static_cast<uint32_t>(base_submesh->GetNE());

    if (n_mech_elements != static_cast<uint32_t>(expected_mech_elements)) {
        error = "MechanicalSubMeshSpace: SubMesh element count disagrees with mechanical region mask";
        return false;
    }

    // 3. Verify 0 Pyramid5 elements & build exact parent/mech/FM bijections.
    mech_pyramid5_count = 0u;
    mech_elem_to_parent.resize(n_mech_elements, 0u);
    parent_elem_to_mech.assign(n_parent_elements, -1);

    const mfem::Array<int> &parent_elem_map = base_submesh->GetParentElementIDMap();
    for (int e = 0; e < base_submesh->GetNE(); ++e) {
        if (base_submesh->GetElementGeometry(e) == mfem::Geometry::PYRAMID) {
            ++mech_pyramid5_count;
        }
        const int pe = parent_elem_map[e];
        if (pe < 0 || static_cast<uint32_t>(pe) >= n_parent_elements) {
            error = "MechanicalSubMeshSpace: invalid parent element index from SubMesh";
            return false;
        }
        mech_elem_to_parent[static_cast<size_t>(e)] = static_cast<uint32_t>(pe);
        parent_elem_to_mech[static_cast<size_t>(pe)] = e;
    }
    if (mech_pyramid5_count != 0u) {
        error = "MechanicalSubMeshSpace: mechanical SubMesh must contain 0 Pyramid5 elements";
        return false;
    }

    mech_air_only_vertex_count = 0u;
    std::vector<uint32_t> base_vert_to_parent(unsplit_mech_vertex_count, 0u);
    const mfem::Array<int> &parent_vert_map = base_submesh->GetParentVertexIDMap();
    for (int v = 0; v < base_submesh->GetNV(); ++v) {
        const int pv = parent_vert_map[v];
        if (pv < 0 || static_cast<uint32_t>(pv) >= n_parent_vertices) {
            error = "MechanicalSubMeshSpace: invalid parent vertex index from SubMesh";
            return false;
        }
        const uint32_t pvu = static_cast<uint32_t>(pv);
        if (parent_vertex_in_mech[pvu] == 0u) {
            ++mech_air_only_vertex_count;
        }
        base_vert_to_parent[static_cast<size_t>(v)] = pvu;
    }
    if (mech_air_only_vertex_count != 0u) {
        error = "MechanicalSubMeshSpace: mechanical SubMesh contains air-only vertices";
        return false;
    }

    schoenberg_interfaces.clear();
    schoenberg_split_facets.clear();
    bdr_elem_is_schoenberg_interface.clear();
    std::vector<int> bdr_elem_to_schoenberg_idx;

    if (interfaces.empty()) {
        submesh = std::move(base_submesh);
        mech_vertex_to_parent = base_vert_to_parent;
        parent_vertex_to_mech.assign(n_parent_vertices, -1);
        fm_vertex_to_mech.assign(n_parent_vertices, -1);
        for (int v = 0; v < submesh->GetNV(); ++v) {
            const uint32_t pvu = mech_vertex_to_parent[static_cast<size_t>(v)];
            parent_vertex_to_mech[pvu] = v;
            if (parent_vertex_in_fm[pvu] != 0u) {
                fm_vertex_to_mech[pvu] = v;
            }
        }
        bdr_elem_is_schoenberg_interface.assign(static_cast<size_t>(submesh->GetNBE()), 0u);
        bdr_elem_to_schoenberg_idx.assign(static_cast<size_t>(submesh->GetNBE()), -1);
    } else {
        // 3b. Schoenberg linear-slip interface topology splitting on Omega_mech:
        //     Detect every shared interior facet separating cell_marker_a and cell_marker_b,
        //     partition each vertex's incident elements into bonded-face-connected clusters,
        //     duplicate vertices across the cut, and rebuild a conforming split mfem::Mesh
        //     whose coincident boundary facet pairs carry cohesive K_if / D_if bilinear forms.
        schoenberg_interfaces = interfaces;
        const int n_faces_base = base_submesh->GetNumFaces();
        std::vector<uint8_t> is_interface_face(static_cast<size_t>(n_faces_base), 0u);
        std::vector<size_t> iface_match_counts(interfaces.size(), 0u);

        struct RawSplitFace {
            uint32_t iface_idx = 0u;
            int elem_a = -1;
            int elem_b = -1;
            uint8_t arity = 0u;
            std::array<int, 4> old_verts{{-1, -1, -1, -1}};
        };
        std::vector<RawSplitFace> raw_split_faces;

        for (int f = 0; f < n_faces_base; ++f) {
            int e1 = -1, e2 = -1;
            base_submesh->GetFaceElements(f, &e1, &e2);
            if (e1 < 0 || e2 < 0) {
                continue;
            }
            const uint32_t a1 = static_cast<uint32_t>(base_submesh->GetAttribute(e1));
            const uint32_t a2 = static_cast<uint32_t>(base_submesh->GetAttribute(e2));
            if (a1 == a2) {
                continue;
            }
            for (size_t idx = 0; idx < interfaces.size(); ++idx) {
                const auto &spec = interfaces[idx];
                int ea = -1, eb = -1;
                if (a1 == spec.cell_marker_a && a2 == spec.cell_marker_b) {
                    ea = e1;
                    eb = e2;
                } else if (a1 == spec.cell_marker_b && a2 == spec.cell_marker_a) {
                    ea = e2;
                    eb = e1;
                } else {
                    continue;
                }
                mfem::Array<int> fverts;
                base_submesh->GetFaceVertices(f, fverts);
                const uint8_t arity = static_cast<uint8_t>(fverts.Size());
                if (arity != 3u && arity != 4u) {
                    error = "schoenberg_interface_unsupported_facet: expected triangular or quad interior facet";
                    return false;
                }
                if (spec.interface_facet_marker != 0u) {
                    uint32_t pv[4] = {0u, 0u, 0u, 0u};
                    for (uint8_t k = 0; k < arity; ++k) {
                        pv[k] = base_vert_to_parent[static_cast<size_t>(fverts[k])];
                    }
                    const auto it_pf = parent_facet_table.find(make_mechanical_face_key(pv, arity));
                    if (it_pf != parent_facet_table.end() &&
                        it_pf->second.marker != spec.interface_facet_marker) {
                        continue;
                    }
                }
                RawSplitFace rsf{};
                rsf.iface_idx = static_cast<uint32_t>(idx);
                rsf.elem_a = ea;
                rsf.elem_b = eb;
                rsf.arity = arity;
                for (uint8_t k = 0; k < arity; ++k) {
                    rsf.old_verts[k] = fverts[k];
                }
                raw_split_faces.push_back(rsf);
                is_interface_face[static_cast<size_t>(f)] = 1u;
                ++iface_match_counts[idx];
                break;
            }
        }

        for (size_t idx = 0; idx < interfaces.size(); ++idx) {
            if (iface_match_counts[idx] == 0u) {
                error =
                    "schoenberg_interface_no_contact_faces: Schoenberg interface " + std::to_string(idx) +
                    " between cell markers " + std::to_string(interfaces[idx].cell_marker_a) + " and " +
                    std::to_string(interfaces[idx].cell_marker_b) + " matched 0 shared interior facets";
                return false;
            }
        }

        // Build bonded-face adjacency between mechanical elements (excluding cut interface faces).
        std::vector<std::vector<int>> bonded_adj(n_mech_elements);
        for (int f = 0; f < n_faces_base; ++f) {
            if (is_interface_face[static_cast<size_t>(f)] != 0u) {
                continue;
            }
            int e1 = -1, e2 = -1;
            base_submesh->GetFaceElements(f, &e1, &e2);
            if (e1 >= 0 && e2 >= 0) {
                bonded_adj[static_cast<size_t>(e1)].push_back(e2);
                bonded_adj[static_cast<size_t>(e2)].push_back(e1);
            }
        }

        std::vector<std::vector<int>> base_v_to_elems(unsplit_mech_vertex_count);
        for (int e = 0; e < static_cast<int>(n_mech_elements); ++e) {
            mfem::Array<int> ev;
            base_submesh->GetElementVertices(e, ev);
            for (int k = 0; k < ev.Size(); ++k) {
                base_v_to_elems[static_cast<size_t>(ev[k])].push_back(e);
            }
        }

        // Partition each vertex's star into bonded-face-connected clusters and allocate split vertex IDs.
        std::vector<int> split_vert_to_base(unsplit_mech_vertex_count);
        std::iota(split_vert_to_base.begin(), split_vert_to_base.end(), 0);
        std::vector<std::unordered_map<int, int>> elem_oldv_to_newv(n_mech_elements);

        std::vector<int> in_star(n_mech_elements, -1);
        std::vector<int> visited(n_mech_elements, -1);
        for (int v = 0; v < static_cast<int>(unsplit_mech_vertex_count); ++v) {
            const auto &star = base_v_to_elems[static_cast<size_t>(v)];
            if (star.empty()) {
                continue;
            }
            for (int e : star) {
                in_star[static_cast<size_t>(e)] = v;
            }
            std::vector<std::vector<int>> clusters;
            for (int seed : star) {
                if (visited[static_cast<size_t>(seed)] == v) {
                    continue;
                }
                std::vector<int> cluster;
                std::queue<int> q;
                visited[static_cast<size_t>(seed)] = v;
                q.push(seed);
                while (!q.empty()) {
                    const int cur = q.front();
                    q.pop();
                    cluster.push_back(cur);
                    for (int nbr : bonded_adj[static_cast<size_t>(cur)]) {
                        if (in_star[static_cast<size_t>(nbr)] == v &&
                            visited[static_cast<size_t>(nbr)] != v) {
                            visited[static_cast<size_t>(nbr)] = v;
                            q.push(nbr);
                        }
                    }
                }
                std::sort(cluster.begin(), cluster.end());
                clusters.push_back(std::move(cluster));
            }
            std::sort(clusters.begin(), clusters.end(),
                      [](const auto &a, const auto &b) { return a.front() < b.front(); });
            for (size_t ci = 0; ci < clusters.size(); ++ci) {
                int assigned_v = v;
                if (ci > 0u) {
                    assigned_v = static_cast<int>(split_vert_to_base.size());
                    split_vert_to_base.push_back(v);
                }
                for (int e : clusters[ci]) {
                    elem_oldv_to_newv[static_cast<size_t>(e)][v] = assigned_v;
                }
            }
        }

        n_mech_vertices = static_cast<uint32_t>(split_vert_to_base.size());
        const int n_orig_bdr = base_submesh->GetNBE();
        const int n_split_bdr = 2 * static_cast<int>(raw_split_faces.size());
        auto split_mesh = std::make_unique<mfem::Mesh>(
            3,
            static_cast<int>(n_mech_vertices),
            static_cast<int>(n_mech_elements),
            n_orig_bdr + n_split_bdr,
            3);

        for (uint32_t nv = 0; nv < n_mech_vertices; ++nv) {
            const double *x = base_submesh->GetVertex(split_vert_to_base[nv]);
            split_mesh->AddVertex(x);
        }

        for (int e = 0; e < static_cast<int>(n_mech_elements); ++e) {
            mfem::Array<int> ev;
            base_submesh->GetElementVertices(e, ev);
            int nv_buf[8] = {};
            for (int k = 0; k < ev.Size(); ++k) {
                nv_buf[k] = elem_oldv_to_newv[static_cast<size_t>(e)].at(ev[k]);
            }
            const int attr = base_submesh->GetAttribute(e);
            switch (base_submesh->GetElementGeometry(e)) {
                case mfem::Geometry::TETRAHEDRON:
                    split_mesh->AddTet(nv_buf, attr);
                    break;
                case mfem::Geometry::PRISM:
                    split_mesh->AddWedge(nv_buf, attr);
                    break;
                case mfem::Geometry::CUBE:
                    split_mesh->AddHex(nv_buf, attr);
                    break;
                default:
                    error = "MechanicalSubMeshSpace: unsupported element geometry during Schoenberg interface split";
                    return false;
            }
        }

        int max_bdr_attr = 1;
        for (int be = 0; be < n_orig_bdr; ++be) {
            const int fidx = base_submesh->GetBdrElementFaceIndex(be);
            int e1 = -1, e2 = -1;
            base_submesh->GetFaceElements(fidx, &e1, &e2);
            const int owner_e = (e1 >= 0) ? e1 : e2;
            if (owner_e < 0) {
                error = "MechanicalSubMeshSpace: exterior boundary element missing owning element during split";
                return false;
            }
            mfem::Array<int> bverts;
            base_submesh->GetBdrElementVertices(be, bverts);
            int nbv[4] = {};
            for (int k = 0; k < bverts.Size(); ++k) {
                nbv[k] = elem_oldv_to_newv[static_cast<size_t>(owner_e)].at(bverts[k]);
            }
            const int battr = std::max(1, base_submesh->GetBdrAttribute(be));
            max_bdr_attr = std::max(max_bdr_attr, battr);
            if (bverts.Size() == 3) {
                split_mesh->AddBdrTriangle(nbv, battr);
            } else if (bverts.Size() == 4) {
                split_mesh->AddBdrQuad(nbv, battr);
            } else {
                error = "MechanicalSubMeshSpace: unsupported boundary facet arity during Schoenberg split";
                return false;
            }
        }

        struct ExpectedSplitBdr {
            uint32_t iface_idx = 0u;
            int elem_a = -1;
            int elem_b = -1;
            uint8_t arity = 0u;
            std::array<int, 4> va{{-1, -1, -1, -1}};
            std::array<int, 4> vb{{-1, -1, -1, -1}};
        };
        std::vector<ExpectedSplitBdr> expected_splits;
        expected_splits.reserve(raw_split_faces.size());
        const int schoenberg_bdr_attr_base = max_bdr_attr + 1000;

        for (const auto &rsf : raw_split_faces) {
            ExpectedSplitBdr es{};
            es.iface_idx = rsf.iface_idx;
            es.elem_a = rsf.elem_a;
            es.elem_b = rsf.elem_b;
            es.arity = rsf.arity;
            bool any_diff = false;
            for (uint8_t k = 0; k < rsf.arity; ++k) {
                es.va[k] = elem_oldv_to_newv[static_cast<size_t>(rsf.elem_a)].at(rsf.old_verts[k]);
                es.vb[k] = elem_oldv_to_newv[static_cast<size_t>(rsf.elem_b)].at(rsf.old_verts[k]);
                if (es.va[k] != es.vb[k]) {
                    any_diff = true;
                }
            }
            if (!any_diff) {
                error =
                    "schoenberg_interface_unsplit_facet: interface facet between elements " +
                    std::to_string(rsf.elem_a) + " and " + std::to_string(rsf.elem_b) +
                    " could not be decoupled due to bonded perimeter loop";
                return false;
            }
            const int battr = schoenberg_bdr_attr_base + static_cast<int>(rsf.iface_idx);
            if (rsf.arity == 3u) {
                split_mesh->AddBdrTriangle(es.va.data(), battr);
                split_mesh->AddBdrTriangle(es.vb.data(), battr);
            } else {
                split_mesh->AddBdrQuad(es.va.data(), battr);
                split_mesh->AddBdrQuad(es.vb.data(), battr);
            }
            expected_splits.push_back(es);
        }

        split_mesh->FinalizeMesh(1, true);

        // Build vertex-to-parent maps on split mesh (ensuring fm_vertex_to_mech points to an FM-side vertex).
        mech_vertex_to_parent.resize(n_mech_vertices, 0u);
        parent_vertex_to_mech.assign(n_parent_vertices, -1);
        fm_vertex_to_mech.assign(n_parent_vertices, -1);
        for (uint32_t nv = 0; nv < n_mech_vertices; ++nv) {
            const uint32_t pvu = base_vert_to_parent[static_cast<size_t>(split_vert_to_base[nv])];
            mech_vertex_to_parent[nv] = pvu;
            if (parent_vertex_to_mech[pvu] < 0) {
                parent_vertex_to_mech[pvu] = static_cast<int32_t>(nv);
            }
        }
        for (int e = 0; e < split_mesh->GetNE(); ++e) {
            const uint32_t marker = static_cast<uint32_t>(split_mesh->GetAttribute(e));
            const bool is_fm = fm_region_markers.empty()
                ? (marker != 0u)
                : (fm_region_markers.find(marker) != fm_region_markers.end());
            if (!is_fm) {
                continue;
            }
            mfem::Array<int> ev;
            split_mesh->GetElementVertices(e, ev);
            for (int k = 0; k < ev.Size(); ++k) {
                const int mv = ev[k];
                const uint32_t pvu = mech_vertex_to_parent[static_cast<size_t>(mv)];
                if (parent_vertex_in_fm[pvu] != 0u && fm_vertex_to_mech[pvu] < 0) {
                    fm_vertex_to_mech[pvu] = mv;
                }
            }
        }

        // Index finalized boundary elements by (owner_elem, sorted submesh vertex key) to pair A/B exactly.
        struct SplitBdrLookupKey {
            int owner_elem = -1;
            MechanicalFaceKey face_key{};
            bool operator==(const SplitBdrLookupKey &o) const noexcept {
                return owner_elem == o.owner_elem && face_key == o.face_key;
            }
        };
        struct SplitBdrLookupHash {
            size_t operator()(const SplitBdrLookupKey &k) const noexcept {
                const size_t h1 = std::hash<int>{}(k.owner_elem);
                const size_t h2 = MechanicalFaceKeyHash{}(k.face_key);
                return h1 ^ (h2 + 0x9e3779b97f4a7c15ULL + (h1 << 6) + (h1 >> 2));
            }
        };
        std::unordered_map<SplitBdrLookupKey, int, SplitBdrLookupHash> split_bdr_map;
        split_bdr_map.reserve(static_cast<size_t>(split_mesh->GetNBE()) * 2u);
        for (int be = 0; be < split_mesh->GetNBE(); ++be) {
            const int fidx = split_mesh->GetBdrElementFaceIndex(be);
            int e1 = -1, e2 = -1;
            split_mesh->GetFaceElements(fidx, &e1, &e2);
            const int owner_e = (e1 >= 0) ? e1 : e2;
            mfem::Array<int> bverts;
            split_mesh->GetBdrElementVertices(be, bverts);
            const uint8_t arity = static_cast<uint8_t>(bverts.Size());
            if (owner_e < 0 || (arity != 3u && arity != 4u)) {
                continue;
            }
            uint32_t sv[4] = {0u, 0u, 0u, 0u};
            for (uint8_t k = 0; k < arity; ++k) {
                sv[k] = static_cast<uint32_t>(bverts[k]);
            }
            split_bdr_map[{owner_e, make_mechanical_face_key(sv, arity)}] = be;
        }

        bdr_elem_is_schoenberg_interface.assign(static_cast<size_t>(split_mesh->GetNBE()), 0u);
        bdr_elem_to_schoenberg_idx.assign(static_cast<size_t>(split_mesh->GetNBE()), -1);
        schoenberg_split_facets.reserve(expected_splits.size());

        for (const auto &es : expected_splits) {
            uint32_t key_a_v[4] = {0u, 0u, 0u, 0u};
            uint32_t key_b_v[4] = {0u, 0u, 0u, 0u};
            for (uint8_t k = 0; k < es.arity; ++k) {
                key_a_v[k] = static_cast<uint32_t>(es.va[k]);
                key_b_v[k] = static_cast<uint32_t>(es.vb[k]);
            }
            const auto it_a = split_bdr_map.find({es.elem_a, make_mechanical_face_key(key_a_v, es.arity)});
            const auto it_b = split_bdr_map.find({es.elem_b, make_mechanical_face_key(key_b_v, es.arity)});
            if (it_a == split_bdr_map.end() || it_b == split_bdr_map.end() ||
                it_a->second == it_b->second) {
                error = "MechanicalSubMeshSpace: failed to locate split Schoenberg boundary facet pair after FinalizeMesh";
                return false;
            }
            const int be_a = it_a->second;
            const int be_b = it_b->second;

            mfem::Array<int> bva, bvb;
            split_mesh->GetBdrElementVertices(be_a, bva);
            split_mesh->GetBdrElementVertices(be_b, bvb);
            if (bva.Size() != es.arity || bvb.Size() != es.arity) {
                error = "MechanicalSubMeshSpace: split Schoenberg facet arity mismatch";
                return false;
            }

            SchoenbergSplitFacet sf{};
            sf.interface_index = es.iface_idx;
            sf.elem_a = es.elem_a;
            sf.elem_b = es.elem_b;
            sf.bdr_elem_a = be_a;
            sf.bdr_elem_b = be_b;
            sf.arity = es.arity;
            for (uint8_t k = 0; k < es.arity; ++k) {
                sf.verts_a[k] = bva[k];
                sf.verts_b[k] = bvb[k];
            }
            std::array<bool, 4> used_b{{false, false, false, false}};
            for (uint8_t k = 0; k < es.arity; ++k) {
                const uint32_t pva = mech_vertex_to_parent[static_cast<size_t>(bva[k])];
                int match_m = -1;
                for (uint8_t m = 0; m < es.arity; ++m) {
                    if (!used_b[m] && mech_vertex_to_parent[static_cast<size_t>(bvb[m])] == pva) {
                        match_m = static_cast<int>(m);
                        used_b[m] = true;
                        break;
                    }
                }
                if (match_m < 0) {
                    error = "MechanicalSubMeshSpace: failed to pair split Schoenberg facet vertices across interface";
                    return false;
                }
                sf.perm_a_to_b[k] = match_m;
            }

            // Compute facet area and outward normal from elem_a toward elem_b.
            std::vector<Vec3> pts(es.arity);
            for (uint8_t k = 0; k < es.arity; ++k) {
                const double *x = split_mesh->GetVertex(bva[k]);
                pts[k] = {x[0], x[1], x[2]};
            }
            double area = 0.0;
            Vec3 vec_area{0.0, 0.0, 0.0};
            Vec3 fcent{0.0, 0.0, 0.0};
            for (uint8_t k = 0; k < es.arity; ++k) {
                for (int c = 0; c < 3; ++c) fcent[c] += pts[k][c] / static_cast<double>(es.arity);
            }
            for (uint8_t k = 1; k + 1u < es.arity; ++k) {
                const Vec3 cr = cross3(sub3(pts[k], pts[0]), sub3(pts[k + 1u], pts[0]));
                area += 0.5 * norm3(cr);
                for (int c = 0; c < 3; ++c) vec_area[c] += 0.5 * cr[c];
            }
            sf.area_m2 = area;
            const double vn = norm3(vec_area);
            Vec3 n_ab = (vn > 0.0) ? Vec3{vec_area[0] / vn, vec_area[1] / vn, vec_area[2] / vn}
                                   : interfaces[es.iface_idx].normal_lab;
            mfem::Array<int> eva;
            split_mesh->GetElementVertices(es.elem_a, eva);
            Vec3 ca{0.0, 0.0, 0.0};
            for (int k = 0; k < eva.Size(); ++k) {
                const double *x = split_mesh->GetVertex(eva[k]);
                for (int c = 0; c < 3; ++c) ca[c] += x[c] / static_cast<double>(eva.Size());
            }
            if (dot3(n_ab, sub3(ca, fcent)) > 0.0) {
                n_ab = {-n_ab[0], -n_ab[1], -n_ab[2]};
            }
            sf.normal_a_to_b = n_ab;

            bdr_elem_is_schoenberg_interface[static_cast<size_t>(be_a)] = 1u;
            bdr_elem_is_schoenberg_interface[static_cast<size_t>(be_b)] = 1u;
            bdr_elem_to_schoenberg_idx[static_cast<size_t>(be_a)] = static_cast<int>(es.iface_idx);
            bdr_elem_to_schoenberg_idx[static_cast<size_t>(be_b)] = static_cast<int>(es.iface_idx);
            schoenberg_split_facets.push_back(sf);
        }

        submesh = std::move(split_mesh);
    }

    // Verify bijection completeness on every mechanical & FM parent vertex.
    for (uint32_t pv = 0; pv < n_parent_vertices; ++pv) {
        if (parent_vertex_in_mech[pv] != 0u && parent_vertex_to_mech[pv] < 0) {
            error = "MechanicalSubMeshSpace: mechanical parent vertex missing from SubMesh bijection";
            return false;
        }
        if (parent_vertex_in_fm[pv] != 0u && fm_vertex_to_mech[pv] < 0) {
            error = "MechanicalSubMeshSpace: FM parent vertex missing from fm_vertex_to_mech bijection";
            return false;
        }
    }

    // 4. Compute global and per-region bounding boxes on Omega_mech.
    mech_bbox_min = {
        std::numeric_limits<double>::infinity(),
        std::numeric_limits<double>::infinity(),
        std::numeric_limits<double>::infinity(),
    };
    mech_bbox_max = {
        -std::numeric_limits<double>::infinity(),
        -std::numeric_limits<double>::infinity(),
        -std::numeric_limits<double>::infinity(),
    };
    region_bbox_min.clear();
    region_bbox_max.clear();

    for (int e = 0; e < submesh->GetNE(); ++e) {
        const uint32_t rmarker = static_cast<uint32_t>(submesh->GetAttribute(e));
        auto &rmin = region_bbox_min.emplace(rmarker, Vec3{
            std::numeric_limits<double>::infinity(),
            std::numeric_limits<double>::infinity(),
            std::numeric_limits<double>::infinity(),
        }).first->second;
        auto &rmax = region_bbox_max.emplace(rmarker, Vec3{
            -std::numeric_limits<double>::infinity(),
            -std::numeric_limits<double>::infinity(),
            -std::numeric_limits<double>::infinity(),
        }).first->second;

        mfem::Array<int> verts;
        submesh->GetElementVertices(e, verts);
        for (int k = 0; k < verts.Size(); ++k) {
            const double *x = submesh->GetVertex(verts[k]);
            for (int a = 0; a < 3; ++a) {
                mech_bbox_min[a] = std::min(mech_bbox_min[a], x[a]);
                mech_bbox_max[a] = std::max(mech_bbox_max[a], x[a]);
                rmin[a] = std::min(rmin[a], x[a]);
                rmax[a] = std::max(rmax[a], x[a]);
            }
        }
    }

    const double diag = norm3(sub3(mech_bbox_max, mech_bbox_min));
    const double face_tol = (std::isfinite(diag) && diag > 0.0) ? std::max(diag * 1e-6, 1e-15) : 1e-12;

    // 5. Reconstruct SubMesh boundary attributes via FaceKey + GetParentVertexIDMap()
    //    (recovers MATERIAL_INTERFACE facets on dOmega_mech cap dOmega_air that MFEM SubMesh resets!).
    reconstructed_interface_face_count = 0u;
    facekey_attribute_mismatch_count = 0u;
    boundary_facets.clear();
    boundary_facets.reserve(static_cast<size_t>(submesh->GetNBE()));

    for (int be = 0; be < submesh->GetNBE(); ++be) {
        mfem::Array<int> bverts;
        submesh->GetBdrElementVertices(be, bverts);
        const uint8_t arity = static_cast<uint8_t>(bverts.Size());
        if (arity != 3u && arity != 4u) {
            continue;
        }
        uint32_t parent_verts[4] = {0u, 0u, 0u, 0u};
        for (uint8_t k = 0; k < arity; ++k) {
            parent_verts[k] = mech_vertex_to_parent[static_cast<size_t>(bverts[k])];
        }
        const MechanicalFaceKey fk = make_mechanical_face_key(parent_verts, arity);

        const bool is_schoenberg =
            (static_cast<size_t>(be) < bdr_elem_is_schoenberg_interface.size() &&
             bdr_elem_is_schoenberg_interface[static_cast<size_t>(be)] != 0u);
        int bdr_attr = submesh->GetBdrAttribute(be);
        bool from_interface = false;
        bool matched_parent = false;
        if (!is_schoenberg) {
            auto it = parent_facet_table.find(fk);
            if (it != parent_facet_table.end()) {
                matched_parent = true;
                bdr_attr = static_cast<int>(it->second.marker);
                from_interface = (it->second.role == FULLMAG_FEM_FACET_ROLE_MATERIAL_INTERFACE);
                if (from_interface) {
                    ++reconstructed_interface_face_count;
                }
            }
        }
        if (bdr_attr <= 0) {
            bdr_attr = 1;
        }
        submesh->SetBdrAttribute(be, bdr_attr);

        // Identify owning mechanical element & outward unit normal.
        int elem1 = -1;
        int elem2 = -1;
        int face_idx = submesh->GetBdrElementFaceIndex(be);
        submesh->GetFaceElements(face_idx, &elem1, &elem2);
        const int owner_elem = (elem1 >= 0) ? elem1 : elem2;
        const uint32_t region_marker = (owner_elem >= 0)
            ? static_cast<uint32_t>(submesh->GetAttribute(owner_elem))
            : 1u;

        // Compute element interior centroid for outward normal orientation.
        Vec3 elem_center{0.0, 0.0, 0.0};
        if (owner_elem >= 0) {
            mfem::Array<int> ev;
            submesh->GetElementVertices(owner_elem, ev);
            for (int k = 0; k < ev.Size(); ++k) {
                const double *x = submesh->GetVertex(ev[k]);
                elem_center[0] += x[0];
                elem_center[1] += x[1];
                elem_center[2] += x[2];
            }
            if (ev.Size() > 0) {
                const double inv = 1.0 / static_cast<double>(ev.Size());
                elem_center[0] *= inv;
                elem_center[1] *= inv;
                elem_center[2] *= inv;
            }
        }

        // Compute polygon area, centroid, and outward normal.
        std::vector<Vec3> pts(arity);
        for (uint8_t k = 0; k < arity; ++k) {
            const double *x = submesh->GetVertex(bverts[k]);
            pts[k] = {x[0], x[1], x[2]};
        }
        double total_area = 0.0;
        Vec3 wcenter{0.0, 0.0, 0.0};
        Vec3 vec_area{0.0, 0.0, 0.0};
        for (uint8_t k = 1; k + 1u < arity; ++k) {
            const Vec3 cr = cross3(sub3(pts[k], pts[0]), sub3(pts[k + 1u], pts[0]));
            const double tri_a = 0.5 * norm3(cr);
            total_area += tri_a;
            for (int a = 0; a < 3; ++a) {
                wcenter[a] += tri_a * (pts[0][a] + pts[k][a] + pts[k + 1u][a]) / 3.0;
                vec_area[a] += 0.5 * cr[a];
            }
        }
        Vec3 centroid = pts[0];
        Vec3 normal{0.0, 0.0, 1.0};
        if (total_area > 0.0) {
            centroid = {wcenter[0] / total_area, wcenter[1] / total_area, wcenter[2] / total_area};
            const double vn = norm3(vec_area);
            if (vn > 0.0) {
                normal = {vec_area[0] / vn, vec_area[1] / vn, vec_area[2] / vn};
            }
            if (dot3(normal, sub3(elem_center, centroid)) > 0.0) {
                normal = {-normal[0], -normal[1], -normal[2]};
            }
        }

        MechanicalBoundaryFacetInfo info{};
        info.submesh_bdr_elem = be;
        info.submesh_elem = owner_elem;
        info.region_marker = region_marker;
        info.reconstructed_bdr_attr = bdr_attr;
        info.from_parent_material_interface = from_interface;
        info.matched_parent_facet = matched_parent;
        info.is_schoenberg_interface = is_schoenberg;
        info.schoenberg_interface_index =
            (static_cast<size_t>(be) < bdr_elem_to_schoenberg_idx.size())
                ? bdr_elem_to_schoenberg_idx[static_cast<size_t>(be)]
                : -1;
        info.parent_face_key = fk;
        info.submesh_vertices.resize(arity);
        for (uint8_t k = 0; k < arity; ++k) {
            info.submesh_vertices[k] = bverts[k];
        }
        info.centroid = centroid;
        info.outward_normal = normal;
        info.area_m2 = total_area;

        if (!is_schoenberg) {
            const Vec3 &rmin = region_bbox_min[region_marker];
            const Vec3 &rmax = region_bbox_max[region_marker];
            for (int f = 0; f < 6; ++f) {
                if (dot3(normal, kCardinalNormals[f]) <= 0.9) {
                    continue;
                }
                const int axis = f / 2;
                const bool is_max = (f % 2) == 1;
                const double g_target = is_max ? mech_bbox_max[axis] : mech_bbox_min[axis];
                const double r_target = is_max ? rmax[axis] : rmin[axis];
                bool all_g = true;
                bool all_r = true;
                for (const Vec3 &p : pts) {
                    if (std::abs(p[axis] - g_target) > face_tol) {
                        all_g = false;
                    }
                    if (std::abs(p[axis] - r_target) > face_tol) {
                        all_r = false;
                    }
                }
                info.global_face_mask[static_cast<size_t>(f)] = all_g;
                info.region_face_mask[static_cast<size_t>(f)] = all_r;
            }
        }
        boundary_facets.push_back(std::move(info));
    }

    submesh->SetAttributes();

    // Verify reconstructed attributes on submesh match FaceKey parent lookup.
    for (const auto &bf : boundary_facets) {
        if (bf.matched_parent_facet &&
            submesh->GetBdrAttribute(bf.submesh_bdr_elem) != bf.reconstructed_bdr_attr) {
            ++facekey_attribute_mismatch_count;
        }
    }
    if (facekey_attribute_mismatch_count != 0u) {
        error = "MechanicalSubMeshSpace: FaceKey boundary attribute verification failed";
        return false;
    }

    // 6. Audit #2 §2 fail-closed non-conforming touching-interface check!
    if (!check_nonconforming_touching_interfaces(error)) {
        return false;
    }

    // 7. Connected-component decomposition of Omega_mech via vertex-shared H^1 connectivity BFS.
    std::vector<std::vector<int>> vert_to_elems(n_mech_vertices);
    for (int e = 0; e < submesh->GetNE(); ++e) {
        mfem::Array<int> verts;
        submesh->GetElementVertices(e, verts);
        for (int k = 0; k < verts.Size(); ++k) {
            vert_to_elems[static_cast<size_t>(verts[k])].push_back(e);
        }
    }

    // A vertex-shared H1 component can contain several solids joined only at
    // a point or along an edge. Record such joints before building its rigid basis.
    std::vector<int> face_parent(submesh->GetNE());
    std::iota(face_parent.begin(), face_parent.end(), 0);
    auto face_root = [&](int e) {
        while (face_parent[e] != e) {
            face_parent[e] = face_parent[face_parent[e]];
            e = face_parent[e];
        }
        return e;
    };
    for (int face = 0; face < submesh->GetNumFaces(); ++face) {
        int left = -1, right = -1;
        submesh->GetFaceElements(face, &left, &right);
        if (left >= 0 && right >= 0) face_parent[face_root(right)] = face_root(left);
    }
    std::vector<std::vector<int>> schoenberg_elem_adj(n_mech_elements);
    for (const auto &sf : schoenberg_split_facets) {
        if (sf.elem_a >= 0 && sf.elem_b >= 0) {
            face_parent[face_root(sf.elem_b)] = face_root(sf.elem_a);
            schoenberg_elem_adj[static_cast<size_t>(sf.elem_a)].push_back(sf.elem_b);
            schoenberg_elem_adj[static_cast<size_t>(sf.elem_b)].push_back(sf.elem_a);
        }
    }
    quasistatic_contact_parent_vertex = -1;
    for (size_t v = 0; v < vert_to_elems.size(); ++v) {
        const auto &adjacent = vert_to_elems[v];
        if (adjacent.empty()) continue;
        const int body = face_root(adjacent.front());
        if (std::any_of(adjacent.begin(), adjacent.end(), [&](int e) { return face_root(e) != body; })) {
            quasistatic_contact_parent_vertex = static_cast<int>(mech_vertex_to_parent[v]);
            break;
        }
    }

    components.clear();
    elem_to_component.assign(n_mech_elements, std::numeric_limits<uint32_t>::max());
    uint32_t next_comp_id = 0u;
    for (int seed = 0; seed < submesh->GetNE(); ++seed) {
        if (elem_to_component[static_cast<size_t>(seed)] != std::numeric_limits<uint32_t>::max()) {
            continue;
        }
        MechanicalConnectedComponent comp{};
        comp.component_id = next_comp_id;
        std::queue<int> q;
        q.push(seed);
        elem_to_component[static_cast<size_t>(seed)] = next_comp_id;

        while (!q.empty()) {
            const int cur = q.front();
            q.pop();
            comp.element_indices.push_back(cur);
            mfem::Array<int> verts;
            submesh->GetElementVertices(cur, verts);
            for (int k = 0; k < verts.Size(); ++k) {
                for (int nbr : vert_to_elems[static_cast<size_t>(verts[k])]) {
                    if (elem_to_component[static_cast<size_t>(nbr)] == std::numeric_limits<uint32_t>::max()) {
                        elem_to_component[static_cast<size_t>(nbr)] = next_comp_id;
                        q.push(nbr);
                    }
                }
            }
            for (int nbr : schoenberg_elem_adj[static_cast<size_t>(cur)]) {
                if (elem_to_component[static_cast<size_t>(nbr)] == std::numeric_limits<uint32_t>::max()) {
                    elem_to_component[static_cast<size_t>(nbr)] = next_comp_id;
                    q.push(nbr);
                }
            }
        }
        std::sort(comp.element_indices.begin(), comp.element_indices.end());
        components.push_back(std::move(comp));
        ++next_comp_id;
    }

    return true;
#endif
}

bool MechanicalSubMeshSpace::validate_quasistatic_topology(std::string &error) const {
    if (quasistatic_contact_parent_vertex < 0) return true;
    error = "quasistatic_lower_dimensional_contact: solids connected only by a vertex or edge at parent vertex "
        + std::to_string(quasistatic_contact_parent_vertex)
        + " require an explicit joint model or a conforming face bond";
    return false;
}

bool MechanicalSubMeshSpace::check_nonconforming_touching_interfaces(std::string &error) const {
    error.clear();
#if !FULLMAG_HAS_MFEM_STACK
    return true;
#else
    if (!submesh || boundary_facets.size() < 2u) {
        return true;
    }
    const double diag = norm3(sub3(mech_bbox_max, mech_bbox_min));
    const double plane_tol = (std::isfinite(diag) && diag > 0.0) ? std::max(diag * 1e-7, 1e-16) : 1e-12;

    // Precompute AABB and vertex coordinates for every boundary facet of submesh.
    const size_t nf = boundary_facets.size();
    std::vector<FacetGeometry> geoms(nf);
    for (size_t i = 0; i < nf; ++i) {
        auto &g = geoms[i];
        g.bmin = {
            std::numeric_limits<double>::infinity(),
            std::numeric_limits<double>::infinity(),
            std::numeric_limits<double>::infinity(),
        };
        g.bmax = {
            -std::numeric_limits<double>::infinity(),
            -std::numeric_limits<double>::infinity(),
            -std::numeric_limits<double>::infinity(),
        };
        g.pts.reserve(boundary_facets[i].submesh_vertices.size());
        for (int vid : boundary_facets[i].submesh_vertices) {
            const double *x = submesh->GetVertex(vid);
            const Vec3 p{x[0], x[1], x[2]};
            g.pts.push_back(p);
            for (int a = 0; a < 3; ++a) {
                g.bmin[a] = std::min(g.bmin[a], p[a]);
                g.bmax[a] = std::max(g.bmax[a], p[a]);
            }
        }
    }

    FacetBoundsTree tree(geoms);
    std::vector<size_t> candidates;
    for (size_t i = 0; i < nf; ++i) {
        const auto &fa = boundary_facets[i];
        const auto &ga = geoms[i];
        if (fa.area_m2 <= 0.0 || fa.is_schoenberg_interface) {
            continue;
        }
        // Build orthonormal tangent basis (u_axis, v_axis) in plane of facet A.
        const Vec3 &na = fa.outward_normal;
        const Vec3 helper = (std::abs(na[0]) < 0.9) ? Vec3{1.0, 0.0, 0.0} : Vec3{0.0, 1.0, 0.0};
        Vec3 u_axis = cross3(na, helper);
        const double un = norm3(u_axis);
        if (un <= 1e-15) {
            continue;
        }
        u_axis = {u_axis[0] / un, u_axis[1] / un, u_axis[2] / un};
        const Vec3 v_axis = cross3(na, u_axis);

        tree.candidates(i, plane_tol, candidates);
        std::vector<Pt2> poly_a;
        for (size_t j : candidates) {
            const auto &fb = boundary_facets[j];
            const auto &gb = geoms[j];
            if (fb.area_m2 <= 0.0 || fb.is_schoenberg_interface) {
                continue;
            }
            // Must have nearly opposite outward normals (two exterior solid faces pressing against each other).
            if (dot3(na, fb.outward_normal) > -0.99) {
                continue;
            }
            // Verify coplanarity of all vertices of facet B with facet A's plane.
            bool coplanar = true;
            for (const Vec3 &pb : gb.pts) {
                if (std::abs(dot3(sub3(pb, fa.centroid), na)) > plane_tol) {
                    coplanar = false;
                    break;
                }
            }
            if (!coplanar) {
                continue;
            }

            // Project both polygons into 2D (u_axis, v_axis) and compute exact intersection area.
            if (poly_a.empty()) {
                poly_a.reserve(ga.pts.size());
                for (const Vec3 &pa : ga.pts) {
                    const Vec3 d = sub3(pa, fa.centroid);
                    poly_a.push_back({dot3(d, u_axis), dot3(d, v_axis)});
                }
            }
            std::vector<Pt2> poly_b;
            poly_b.reserve(gb.pts.size());
            for (const Vec3 &pb : gb.pts) {
                const Vec3 d = sub3(pb, fa.centroid);
                poly_b.push_back({dot3(d, u_axis), dot3(d, v_axis)});
            }
            const std::vector<Pt2> inter = clip_polygon_convex_2d(poly_a, poly_b);
            const double inter_area = std::abs(polygon_signed_area_2d(inter));
            const double min_area = std::min(fa.area_m2, fb.area_m2);
            if (inter_area > 1e-6 * min_area) {
                error =
                    "non-conforming mechanical interface detected between touching solids "
                    "(overlapping boundary facets without conforming shared-face connectivity; "
                    "Audit #2 §2 fail-closed guard)";
                return false;
            }
        }
    }
    return true;
#endif
}

std::vector<int> MechanicalSubMeshSpace::match_boundary_facets(
    uint32_t face_selector_mask,
    uint32_t region_marker) const
{
    std::vector<int> matched;
    const bool select_all = (face_selector_mask & (1u << 6u)) != 0u;
    for (const auto &bf : boundary_facets) {
        if (bf.is_schoenberg_interface) {
            continue;
        }
        if (region_marker != 0u && bf.region_marker != region_marker) {
            continue;
        }
        if (select_all) {
            matched.push_back(bf.submesh_bdr_elem);
            continue;
        }
        const auto &mask = (region_marker != 0u) ? bf.region_face_mask : bf.global_face_mask;
        for (int f = 0; f < 6; ++f) {
            if (((face_selector_mask & (1u << f)) != 0u) && mask[static_cast<size_t>(f)]) {
                matched.push_back(bf.submesh_bdr_elem);
                break;
            }
        }
    }
    return matched;
}

#if FULLMAG_HAS_MFEM_STACK

bool MechanicalSubMeshSpace::map_schoenberg_facet_ip(
    const SchoenbergSplitFacet &sf,
    const mfem::IntegrationPoint &ip_a,
    mfem::IntegrationPoint &out_ip_b) noexcept
{
    out_ip_b = ip_a;
    if (sf.arity == 3u) {
        static constexpr double kTriRef[3][2] = {{0.0, 0.0}, {1.0, 0.0}, {0.0, 1.0}};
        const double l[3] = {1.0 - ip_a.x - ip_a.y, ip_a.x, ip_a.y};
        double xb = 0.0, yb = 0.0;
        for (int k = 0; k < 3; ++k) {
            const int m = sf.perm_a_to_b[static_cast<size_t>(k)];
            if (m < 0 || m >= 3) return false;
            xb += l[k] * kTriRef[m][0];
            yb += l[k] * kTriRef[m][1];
        }
        out_ip_b.x = xb;
        out_ip_b.y = yb;
        out_ip_b.z = 0.0;
        out_ip_b.weight = ip_a.weight;
        return true;
    }
    if (sf.arity == 4u) {
        static constexpr double kQuadRef[4][2] = {{0.0, 0.0}, {1.0, 0.0}, {1.0, 1.0}, {0.0, 1.0}};
        const double x = ip_a.x;
        const double y = ip_a.y;
        const double l[4] = {(1.0 - x) * (1.0 - y), x * (1.0 - y), x * y, (1.0 - x) * y};
        double xb = 0.0, yb = 0.0;
        for (int k = 0; k < 4; ++k) {
            const int m = sf.perm_a_to_b[static_cast<size_t>(k)];
            if (m < 0 || m >= 4) return false;
            xb += l[k] * kQuadRef[m][0];
            yb += l[k] * kQuadRef[m][1];
        }
        out_ip_b.x = xb;
        out_ip_b.y = yb;
        out_ip_b.z = 0.0;
        out_ip_b.weight = ip_a.weight;
        return true;
    }
    return false;
}

uint64_t MechanicalSubMeshSpace::count_split_interface_vdofs(
    const mfem::FiniteElementSpace &u_fespace) const
{
    if (!submesh || schoenberg_split_facets.empty()) {
        return 0ull;
    }
    const int n_scalar = u_fespace.GetNDofs();
    mfem::GridFunction node_coords(const_cast<mfem::FiniteElementSpace *>(&u_fespace));
    if (submesh->GetNodes() != nullptr) {
        submesh->GetNodes(node_coords);
    } else {
        mfem::VectorFunctionCoefficient id_coeff(3, [](const mfem::Vector &x, mfem::Vector &y) {
            y = x;
        });
        node_coords.ProjectCoefficient(id_coeff);
    }
    const double diag = norm3(sub3(mech_bbox_max, mech_bbox_min));
    const double tol = (std::isfinite(diag) && diag > 0.0) ? std::max(diag * 1e-9, 1e-16) : 1e-12;
    const double inv_tol = 1.0 / tol;

    std::unordered_set<int> iface_sdofs;
    for (const auto &sf : schoenberg_split_facets) {
        mfem::Array<int> da, db;
        u_fespace.GetBdrElementDofs(sf.bdr_elem_a, da);
        u_fespace.GetBdrElementDofs(sf.bdr_elem_b, db);
        for (int k = 0; k < da.Size(); ++k) {
            const int s = (da[k] >= 0) ? da[k] : (-1 - da[k]);
            if (s >= 0 && s < n_scalar) iface_sdofs.insert(s);
        }
        for (int k = 0; k < db.Size(); ++k) {
            const int s = (db[k] >= 0) ? db[k] : (-1 - db[k]);
            if (s >= 0 && s < n_scalar) iface_sdofs.insert(s);
        }
    }

    struct QPosKey {
        int64_t x, y, z;
        bool operator==(const QPosKey &o) const noexcept { return x == o.x && y == o.y && z == o.z; }
    };
    struct QPosHash {
        size_t operator()(const QPosKey &k) const noexcept {
            uint64_t h = 1469598103934665603ull;
            for (int64_t v : {k.x, k.y, k.z}) {
                h ^= static_cast<uint64_t>(v);
                h *= 1099511628211ull;
            }
            return static_cast<size_t>(h);
        }
    };
    std::unordered_map<QPosKey, uint32_t, QPosHash> pos_mult;
    pos_mult.reserve(iface_sdofs.size() * 2u);
    for (int s : iface_sdofs) {
        const double px = node_coords(u_fespace.DofToVDof(s, 0));
        const double py = node_coords(u_fespace.DofToVDof(s, 1));
        const double pz = node_coords(u_fespace.DofToVDof(s, 2));
        const QPosKey key{
            static_cast<int64_t>(std::llround(px * inv_tol)),
            static_cast<int64_t>(std::llround(py * inv_tol)),
            static_cast<int64_t>(std::llround(pz * inv_tol)),
        };
        ++pos_mult[key];
    }
    uint64_t dup_scalar = 0ull;
    for (const auto &kv : pos_mult) {
        if (kv.second > 1u) {
            dup_scalar += static_cast<uint64_t>(kv.second - 1u);
        }
    }
    return 3ull * dup_scalar;
}

bool MechanicalSubMeshSpace::resolve_boundary_conditions(
    const mfem::FiniteElementSpace &u_fespace,
    const std::vector<fullmag_fem_mech_bc_desc_v1> &bcs,
    MechanicalConstraintSet &out_constraints,
    std::string &error) const
{
    error.clear();
    out_constraints = {};
    if (!submesh) {
        error = "MechanicalSubMeshSpace is not initialized";
        return false;
    }

    // Map (vector DOF -> prescribed value) so duplicate essential constraints are deduplicated cleanly.
    std::unordered_map<int, double> ess_map;
    std::unordered_set<int> lk_set;
    std::unordered_set<int> pml_set;

    for (const auto &bc : bcs) {
        // facet_marker packs face_selector_mask in low 7 bits and optional region_marker in bits 16..31.
        const uint32_t face_mask = bc.facet_marker & 0x7fu;
        const uint32_t region_marker = (bc.facet_marker >> 16u) & 0xffffu;
        const std::vector<int> facets = match_boundary_facets(face_mask, region_marker);

        if (bc.bc_kind == 1u) { // DirichletClamped / PrescribedDisplacement (value_xyz)
            for (int be : facets) {
                mfem::Array<int> scalar_dofs;
                u_fespace.GetBdrElementDofs(be, scalar_dofs);
                for (int k = 0; k < scalar_dofs.Size(); ++k) {
                    const int s = (scalar_dofs[k] >= 0) ? scalar_dofs[k] : (-1 - scalar_dofs[k]);
                    for (int c = 0; c < 3; ++c) {
                        const int vdof = u_fespace.DofToVDof(s, c);
                        ess_map[vdof] = bc.value_xyz[c];
                    }
                }
            }
        } else if (bc.bc_kind == 2u) { // SlipNormal / RollerSymmetry (value_xyz = optional normal)
            Vec3 n_bc{bc.value_xyz[0], bc.value_xyz[1], bc.value_xyz[2]};
            const double n_norm = norm3(n_bc);
            for (int be : facets) {
                Vec3 n_use = (n_norm > 1e-12)
                    ? Vec3{n_bc[0] / n_norm, n_bc[1] / n_norm, n_bc[2] / n_norm}
                    : boundary_facets[static_cast<size_t>(be)].outward_normal;
                int cardinal_axis = -1;
                for (int a = 0; a < 3; ++a) {
                    if (std::abs(std::abs(n_use[a]) - 1.0) <= 1e-9) {
                        cardinal_axis = a;
                        break;
                    }
                }
                mfem::Array<int> scalar_dofs;
                u_fespace.GetBdrElementDofs(be, scalar_dofs);
                for (int k = 0; k < scalar_dofs.Size(); ++k) {
                    const int s = (scalar_dofs[k] >= 0) ? scalar_dofs[k] : (-1 - scalar_dofs[k]);
                    if (cardinal_axis >= 0) {
                        const int vdof = u_fespace.DofToVDof(s, cardinal_axis);
                        ess_map[vdof] = 0.0;
                    } else {
                        out_constraints.general_roller_constraints.push_back({s, n_use});
                    }
                }
            }
        } else if (bc.bc_kind == 4u) { // LysmerKuhlemeyer
            for (int be : facets) {
                lk_set.insert(be);
            }
        } else if (bc.bc_kind == 5u) { // AdeCfsPml
            for (int be : facets) {
                pml_set.insert(be);
            }
        } else if (bc.bc_kind == 0u || bc.bc_kind == 3u) {
            // Free boundary or traction drive (handled via AcousticDriveAssembler).
        } else {
            error = "unrecognized FEM mechanical boundary condition bc_kind=" +
                    std::to_string(bc.bc_kind);
            return false;
        }
    }

    out_constraints.essential_dofs.reserve(ess_map.size());
    out_constraints.essential_values.reserve(ess_map.size());
    std::vector<std::pair<int, double>> sorted_ess(ess_map.begin(), ess_map.end());
    std::sort(sorted_ess.begin(), sorted_ess.end(),
        [](const auto &a, const auto &b) { return a.first < b.first; });
    for (const auto &kv : sorted_ess) {
        out_constraints.essential_dofs.push_back(kv.first);
        out_constraints.essential_values.push_back(kv.second);
    }

    out_constraints.lk_bdr_elems.assign(lk_set.begin(), lk_set.end());
    std::sort(out_constraints.lk_bdr_elems.begin(), out_constraints.lk_bdr_elems.end());
    out_constraints.pml_bdr_elems.assign(pml_set.begin(), pml_set.end());
    std::sort(out_constraints.pml_bdr_elems.begin(), out_constraints.pml_bdr_elems.end());
    return true;
}

bool MechanicalSubMeshSpace::compute_component_rbms_and_pins(
    const mfem::FiniteElementSpace &u_fespace,
    const mfem::SparseMatrix &mass_matrix,
    const mfem::SparseMatrix *k_rot_matrix,
    const MechanicalConstraintSet &constraints,
    std::string &error)
{
    error.clear();
    if (!submesh) {
        error = "MechanicalSubMeshSpace is not initialized";
        return false;
    }

    if (!validate_quasistatic_topology(error)) return false;

    const int n_scalar = u_fespace.GetNDofs();
    const int n_vdofs = u_fespace.GetVSize();

    // Extract physical coordinates of every scalar DOF of u_fespace (works for both p_u = 1 and p_u = 2!).
    mfem::GridFunction node_coords(const_cast<mfem::FiniteElementSpace *>(&u_fespace));
    submesh->GetNodes(node_coords);
    // If mesh has no high-order Nodes GridFunction (linear mesh with p_u = 1 or 2), project identity x -> x!
    if (submesh->GetNodes() == nullptr) {
        mfem::VectorFunctionCoefficient id_coeff(3, [](const mfem::Vector &x, mfem::Vector &y) {
            y = x;
        });
        node_coords.ProjectCoefficient(id_coeff);
    }
    std::vector<Vec3> dof_coords(static_cast<size_t>(n_scalar));
    for (int s = 0; s < n_scalar; ++s) {
        dof_coords[static_cast<size_t>(s)] = {
            node_coords(u_fespace.DofToVDof(s, 0)),
            node_coords(u_fespace.DofToVDof(s, 1)),
            node_coords(u_fespace.DofToVDof(s, 2)),
        };
    }

    std::vector<uint8_t> ess_mask(static_cast<size_t>(n_vdofs), 0u);
    for (int dof : constraints.essential_dofs) {
        if (dof >= 0 && dof < n_vdofs) {
            ess_mask[static_cast<size_t>(dof)] = 1u;
        }
    }

    // Helper for M-inner product <a, b>_M = a^T M b.
    mfem::Vector mv_tmp(n_vdofs);
    const auto m_dot = [&](const std::vector<double> &a, const std::vector<double> &b) -> double {
        mfem::Vector vb(const_cast<double *>(b.data()), n_vdofs);
        mass_matrix.Mult(vb, mv_tmp);
        double sum = 0.0;
        for (int i = 0; i < n_vdofs; ++i) {
            sum += a[static_cast<size_t>(i)] * mv_tmp(i);
        }
        return sum;
    };

    for (auto &comp : components) {
        std::unordered_set<int> comp_scalar_set;
        for (int e : comp.element_indices) {
            mfem::Array<int> sdofs;
            u_fespace.GetElementDofs(e, sdofs);
            for (int k = 0; k < sdofs.Size(); ++k) {
                const int s = (sdofs[k] >= 0) ? sdofs[k] : (-1 - sdofs[k]);
                comp_scalar_set.insert(s);
            }
        }
        comp.scalar_dof_indices.assign(comp_scalar_set.begin(), comp_scalar_set.end());
        std::sort(comp.scalar_dof_indices.begin(), comp.scalar_dof_indices.end());
        comp.vector_dof_indices.clear();
        comp.vector_dof_indices.reserve(comp.scalar_dof_indices.size() * 3u);
        for (int s : comp.scalar_dof_indices) {
            for (int c = 0; c < 3; ++c) {
                comp.vector_dof_indices.push_back(u_fespace.DofToVDof(s, c));
            }
        }

        // Compute component total mass and center of mass using M * 1_x.
        std::vector<double> ones_x(static_cast<size_t>(n_vdofs), 0.0);
        for (int s : comp.scalar_dof_indices) {
            ones_x[static_cast<size_t>(u_fespace.DofToVDof(s, 0))] = 1.0;
        }
        mfem::Vector v_ones_x(ones_x.data(), n_vdofs);
        mass_matrix.Mult(v_ones_x, mv_tmp);
        double mass_sum = 0.0;
        Vec3 mr_sum{0.0, 0.0, 0.0};
        for (int s : comp.scalar_dof_indices) {
            const double w_s = mv_tmp(u_fespace.DofToVDof(s, 0));
            mass_sum += w_s;
            const Vec3 &p = dof_coords[static_cast<size_t>(s)];
            mr_sum[0] += w_s * p[0];
            mr_sum[1] += w_s * p[1];
            mr_sum[2] += w_s * p[2];
        }
        comp.mass_kg = mass_sum;
        comp.mass_center = (mass_sum > 0.0)
            ? Vec3{mr_sum[0] / mass_sum, mr_sum[1] / mass_sum, mr_sum[2] / mass_sum}
            : Vec3{0.0, 0.0, 0.0};

        // Construct the 6 raw rigid-body mode vectors supported strictly on comp:
        // [Tx, Ty, Tz, Rx, Ry, Rz] about comp.mass_center.
        std::array<std::vector<double>, 6> raw;
        for (int m = 0; m < 6; ++m) {
            raw[static_cast<size_t>(m)].assign(static_cast<size_t>(n_vdofs), 0.0);
        }
        for (int s : comp.scalar_dof_indices) {
            const Vec3 r = sub3(dof_coords[static_cast<size_t>(s)], comp.mass_center);
            const int dx = u_fespace.DofToVDof(s, 0);
            const int dy = u_fespace.DofToVDof(s, 1);
            const int dz = u_fespace.DofToVDof(s, 2);
            raw[0][static_cast<size_t>(dx)] = 1.0;
            raw[1][static_cast<size_t>(dy)] = 1.0;
            raw[2][static_cast<size_t>(dz)] = 1.0;
            // e_x x r = (0, -r_z, r_y)
            raw[3][static_cast<size_t>(dy)] = -r[2];
            raw[3][static_cast<size_t>(dz)] = r[1];
            // e_y x r = (r_z, 0, -r_x)
            raw[4][static_cast<size_t>(dx)] = r[2];
            raw[4][static_cast<size_t>(dz)] = -r[0];
            // e_z x r = (-r_y, r_x, 0)
            raw[5][static_cast<size_t>(dx)] = -r[1];
            raw[5][static_cast<size_t>(dy)] = r[0];
        }

        // First M-orthonormalize all 6 raw rigid-body vectors (without BCs) to get a well-scaled 6D basis Q6.
        std::vector<std::vector<double>> q6;
        for (int m = 0; m < 6; ++m) {
            std::vector<double> v = raw[static_cast<size_t>(m)];
            for (int pass = 0; pass < 2; ++pass) {
                for (const auto &q : q6) {
                    const double proj = m_dot(q, v);
                    for (int dof : comp.vector_dof_indices) {
                        v[static_cast<size_t>(dof)] -= proj * q[static_cast<size_t>(dof)];
                    }
                }
            }
            const double nrm2 = m_dot(v, v);
            if (nrm2 > 1e-30 * std::max(mass_sum, 1e-30)) {
                const double inv = 1.0 / std::sqrt(nrm2);
                for (int dof : comp.vector_dof_indices) {
                    v[static_cast<size_t>(dof)] *= inv;
                }
                q6.push_back(std::move(v));
            }
        }

        const int nq = static_cast<int>(q6.size());
        std::vector<RigidModeCoefficients> constraint_rows;
        for (int dof : comp.vector_dof_indices) {
            if (!ess_mask[dof]) continue;
            RigidModeCoefficients row{};
            for (int a=0; a<nq; ++a) row[a] = q6[a][dof];
            constraint_rows.push_back(row);
        }
        for (const auto &rc : constraints.general_roller_constraints) {
            if (comp_scalar_set.find(rc.node_id) == comp_scalar_set.end()) continue;
            RigidModeCoefficients row{};
            for (int c=0; c<3; ++c) {
                const int dof = u_fespace.DofToVDof(rc.node_id, c);
                for (int a=0; a<nq; ++a) row[a] += rc.unit_normal[c]*q6[a][dof];
            }
            constraint_rows.push_back(row);
        }
        std::vector<std::vector<double>> q_bc;
        if (constraint_rows.empty()) {
            q_bc = std::move(q6);
        } else {
            for (const auto &coeff : rigid_constraint_kernel(nq, constraint_rows)) {
                std::vector<double> mode(n_vdofs, 0.0);
                for (int dof : comp.vector_dof_indices) {
                    if (ess_mask[dof]) continue;
                    for (int a=0; a<nq; ++a) mode[dof] += coeff[a]*q6[a][dof];
                }
                q_bc.push_back(std::move(mode));
            }
        }

        // Next, if K_rot is present, restrict to zero-energy kernel of Q_bc^T K_rot Q_bc
        // (and reject strictly negative K_rot curvature on a free component!).
        comp.rbm_basis_m_orthonormal.clear();
        const int nbc = static_cast<int>(q_bc.size());
        if (k_rot_matrix != nullptr && nbc > 0) {
            const int *offsets = k_rot_matrix->HostReadI();
            const int *columns = k_rot_matrix->HostReadJ();
            const double *values = k_rot_matrix->HostReadData();
            std::array<long double, 36> gram{};
            long double absolute_form = 0.0L;
            for (int row : comp.vector_dof_indices) {
                std::array<long double, 6> action{};
                double max_row = 0.0;
                for (const auto &mode : q_bc) max_row = std::max(max_row, std::abs(mode[row]));
                long double row_bound = 0.0L;
                for (int p = offsets[row]; p < offsets[row + 1]; ++p) {
                    const long double value = values[p];
                    const int col = columns[p];
                    double max_col = 0.0;
                    for (int a = 0; a < nbc; ++a) {
                        action[a] += value * q_bc[a][col];
                        max_col = std::max(max_col, std::abs(q_bc[a][col]));
                    }
                    row_bound += std::abs(value) * max_col;
                }
                absolute_form += max_row * row_bound;
                for (int a = 0; a < nbc; ++a) for (int b = a; b < nbc; ++b) {
                    gram[a * nbc + b] += 0.5L * (q_bc[a][row] * action[b] + q_bc[b][row] * action[a]);
                }
            }
            std::vector<double> g_rot(nbc * nbc);
            for (int a = 0; a < nbc; ++a) for (int b = a; b < nbc; ++b) {
                g_rot[a * nbc + b] = g_rot[b * nbc + a] = static_cast<double>(gram[a * nbc + b]);
            }
            const double tol = static_cast<double>(128 * std::numeric_limits<double>::epsilon() * absolute_form);
            if (!std::isfinite(tol) || !std::all_of(g_rot.begin(), g_rot.end(), [](double x) { return std::isfinite(x); })) {
                error = "quasistatic static Hessian has a non-finite rotational restriction";
                return false;
            }
            std::vector<double> evals, evecs;
            symmetric_eigen_small(nbc, g_rot, evals, evecs);
            for (int k = 0; k < nbc; ++k) {
                if (evals[k] < -tol) {
                    error = "quasistatic static Hessian K + K_rot_2 is indefinite (negative rotational curvature) "
                            "on a free mechanical component; clamp the body or use elastodynamics";
                    return false;
                }
                if (evals[k] > tol) continue;
                std::vector<double> mode(n_vdofs, 0.0);
                for (int a = 0; a < nbc; ++a) {
                    const double coefficient = evecs[k * nbc + a];
                    for (int dof : comp.vector_dof_indices) mode[dof] += coefficient * q_bc[a][dof];
                }
                comp.rbm_basis_m_orthonormal.push_back(std::move(mode));
            }
        } else {
            comp.rbm_basis_m_orthonormal = std::move(q_bc);
        }

        // Final 2-pass M-Gram-Schmidt orthonormalization on comp.rbm_basis_m_orthonormal.
        std::vector<std::vector<double>> ortho;
        ortho.reserve(comp.rbm_basis_m_orthonormal.size());
        for (auto &vec : comp.rbm_basis_m_orthonormal) {
            for (int pass = 0; pass < 2; ++pass) {
                for (const auto &q : ortho) {
                    const double proj = m_dot(q, vec);
                    for (int dof : comp.vector_dof_indices) {
                        vec[static_cast<size_t>(dof)] -= proj * q[static_cast<size_t>(dof)];
                    }
                }
            }
            const double nrm2 = m_dot(vec, vec);
            if (nrm2 > 1e-30) {
                const double inv = 1.0 / std::sqrt(nrm2);
                for (int dof : comp.vector_dof_indices) {
                    vec[static_cast<size_t>(dof)] *= inv;
                }
                ortho.push_back(std::move(vec));
            }
        }
        comp.rbm_basis_m_orthonormal = std::move(ortho);

        // Select well-conditioned 3-2-1 Q_s-rotated isostatic pin nodes if d_null == 6.
        comp.isostatic_pin = {};
        if (comp.rbm_basis_m_orthonormal.size() == 6u && comp.scalar_dof_indices.size() >= 3u) {
            // Choose v0 = node farthest from mass center; v1 = node farthest from v0;
            // v2 = node maximizing |(x - x_v0) x (x_v1 - x_v0)|.
            int v0 = comp.scalar_dof_indices[0];
            double best_d0 = -1.0;
            for (int s : comp.scalar_dof_indices) {
                const double d = norm3(sub3(dof_coords[static_cast<size_t>(s)], comp.mass_center));
                if (d > best_d0) {
                    best_d0 = d;
                    v0 = s;
                }
            }
            int v1 = v0;
            double best_d1 = -1.0;
            for (int s : comp.scalar_dof_indices) {
                const double d = norm3(sub3(dof_coords[static_cast<size_t>(s)], dof_coords[static_cast<size_t>(v0)]));
                if (d > best_d1) {
                    best_d1 = d;
                    v1 = s;
                }
            }
            const Vec3 d01 = sub3(dof_coords[static_cast<size_t>(v1)], dof_coords[static_cast<size_t>(v0)]);
            const double l01 = norm3(d01);
            int v2 = v0;
            double best_area = -1.0;
            for (int s : comp.scalar_dof_indices) {
                if (s == v0 || s == v1) {
                    continue;
                }
                const double a2 = norm3(cross3(d01, sub3(dof_coords[static_cast<size_t>(s)], dof_coords[static_cast<size_t>(v0)])));
                if (a2 > best_area) {
                    best_area = a2;
                    v2 = s;
                }
            }
            if (l01 > 1e-18 && best_area > 1e-12 * l01 * l01) {
                const Vec3 e1{d01[0] / l01, d01[1] / l01, d01[2] / l01};
                const Vec3 d02 = sub3(dof_coords[static_cast<size_t>(v2)], dof_coords[static_cast<size_t>(v0)]);
                const double proj = dot3(d02, e1);
                Vec3 e2_raw{d02[0] - proj * e1[0], d02[1] - proj * e1[1], d02[2] - proj * e1[2]};
                const double l2 = norm3(e2_raw);
                const Vec3 e2{e2_raw[0] / l2, e2_raw[1] / l2, e2_raw[2] / l2};
                const Vec3 e3 = cross3(e1, e2);

                comp.isostatic_pin.valid = true;
                comp.isostatic_pin.node_ids = {v0, v1, v2};
                for (int r = 0; r < 3; ++r) {
                    comp.isostatic_pin.q_s[r][0] = e1[r];
                    comp.isostatic_pin.q_s[r][1] = e2[r];
                    comp.isostatic_pin.q_s[r][2] = e3[r];
                }
                comp.isostatic_pin.pinned_dof_indices = {
                    u_fespace.DofToVDof(v0, 0),
                    u_fespace.DofToVDof(v0, 1),
                    u_fespace.DofToVDof(v0, 2),
                    u_fespace.DofToVDof(v1, 1),
                    u_fespace.DofToVDof(v1, 2),
                    u_fespace.DofToVDof(v2, 2),
                };
            }
        }
    }
    return true;
}

#if defined(MFEM_USE_MPI)

namespace {

struct CoordBitKey {
    uint64_t x = 0u;
    uint64_t y = 0u;
    uint64_t z = 0u;

    bool operator==(const CoordBitKey &o) const noexcept {
        return x == o.x && y == o.y && z == o.z;
    }
};

struct CoordBitKeyHash {
    size_t operator()(const CoordBitKey &k) const noexcept {
        uint64_t h = 1469598103934665603ull;
        h ^= k.x; h *= 1099511628211ull;
        h ^= k.y; h *= 1099511628211ull;
        h ^= k.z; h *= 1099511628211ull;
        return static_cast<size_t>(h);
    }
};

inline CoordBitKey make_coord_bit_key(double cx, double cy, double cz) noexcept {
    // Normalize -0.0 to +0.0 before bit-casting so keys are strictly canonical.
    const double nx = (cx == 0.0) ? 0.0 : cx;
    const double ny = (cy == 0.0) ? 0.0 : cy;
    const double nz = (cz == 0.0) ? 0.0 : cz;
    CoordBitKey k{};
    std::memcpy(&k.x, &nx, sizeof(uint64_t));
    std::memcpy(&k.y, &ny, sizeof(uint64_t));
    std::memcpy(&k.z, &nz, sizeof(uint64_t));
    return k;
}

void enumerate_cell_face_keys(
    uint32_t cell_type,
    const uint32_t *v,
    std::vector<MechanicalFaceKey> &out_faces)
{
    out_faces.clear();
    if (cell_type == FULLMAG_FEM_CELL_TET4) {
        const uint32_t f[4][3] = {
            {v[0], v[1], v[2]}, {v[0], v[1], v[3]},
            {v[0], v[2], v[3]}, {v[1], v[2], v[3]},
        };
        for (int i = 0; i < 4; ++i) out_faces.push_back(make_mechanical_face_key(f[i], 3u));
    } else if (cell_type == FULLMAG_FEM_CELL_PRISM6) {
        const uint32_t tri[2][3] = {{v[0], v[1], v[2]}, {v[3], v[4], v[5]}};
        const uint32_t quad[3][4] = {
            {v[0], v[1], v[4], v[3]},
            {v[1], v[2], v[5], v[4]},
            {v[2], v[0], v[3], v[5]},
        };
        for (int i = 0; i < 2; ++i) out_faces.push_back(make_mechanical_face_key(tri[i], 3u));
        for (int i = 0; i < 3; ++i) out_faces.push_back(make_mechanical_face_key(quad[i], 4u));
    } else if (cell_type == FULLMAG_FEM_CELL_PYRAMID5) {
        const uint32_t quad[4] = {v[0], v[1], v[2], v[3]};
        const uint32_t tri[4][3] = {
            {v[0], v[1], v[4]}, {v[1], v[2], v[4]},
            {v[2], v[3], v[4]}, {v[3], v[0], v[4]},
        };
        out_faces.push_back(make_mechanical_face_key(quad, 4u));
        for (int i = 0; i < 4; ++i) out_faces.push_back(make_mechanical_face_key(tri[i], 3u));
    } else if (cell_type == FULLMAG_FEM_CELL_HEX8) {
        const uint32_t quad[6][4] = {
            {v[0], v[1], v[2], v[3]}, {v[4], v[5], v[6], v[7]},
            {v[0], v[1], v[5], v[4]}, {v[1], v[2], v[6], v[5]},
            {v[2], v[3], v[7], v[6]}, {v[3], v[0], v[4], v[7]},
        };
        for (int i = 0; i < 6; ++i) out_faces.push_back(make_mechanical_face_key(quad[i], 4u));
    }
}

} // namespace

bool partition_multidomain_mesh_parmetis_ncon3(
    MPI_Comm comm,
    const FemMeshRuntimeState &parent_state,
    const std::set<uint32_t> &fm_region_markers,
    const std::vector<uint32_t> &mech_region_markers,
    int displacement_fe_order,
    int demag_fe_order,
    DistributedMultidomainPartitionResult &out_result,
    std::string &error)
{
    error.clear();
    out_result = {};
    ensure_mpi_initialized();

    int mpi_rank = 0;
    int mpi_size = 1;
    MPI_Comm_rank(comm, &mpi_rank);
    MPI_Comm_size(comm, &mpi_size);
    out_result.mpi_rank = mpi_rank;
    out_result.mpi_size = mpi_size;
    out_result.ncon = 3;
    out_result.interface_adjwgt = 50;
    out_result.ubvec = {{1.03f, 1.03f, 1.05f}};

    if (parent_state.n_nodes == 0u || parent_state.n_elements == 0u) {
        error = "partition_multidomain_mesh_parmetis_ncon3: empty parent mesh";
        return false;
    }
    if (mech_region_markers.empty()) {
        error = "partition_multidomain_mesh_parmetis_ncon3: empty mech_region_markers";
        return false;
    }
    if (displacement_fe_order < 1 || displacement_fe_order > 2 ||
        demag_fe_order < 1 || demag_fe_order > 2) {
        error = "partition_multidomain_mesh_parmetis_ncon3: FE orders must be in {1, 2}";
        return false;
    }

    std::set<uint32_t> mech_marker_set;
    uint32_t max_marker = 0u;
    for (uint32_t m : mech_region_markers) {
        if (m == 0u) {
            error = "partition_multidomain_mesh_parmetis_ncon3: marker 0 is reserved for air";
            return false;
        }
        mech_marker_set.insert(m);
        max_marker = std::max(max_marker, m);
    }
    for (uint32_t m : fm_region_markers) {
        max_marker = std::max(max_marker, m);
    }
    const int parent_air_attribute = static_cast<int>(max_marker + 1u);
    out_result.parent_air_attribute = parent_air_attribute;

    const uint32_t n_elems = parent_state.n_elements;
    const uint32_t n_nodes = parent_state.n_nodes;

    // 1. Build serial parent mfem::Mesh + domain membership masks + parent coordinate->vertex map.
    auto parent = std::make_unique<mfem::Mesh>(
        3, static_cast<int>(n_nodes), static_cast<int>(n_elems), 0, 3);
    std::unordered_map<CoordBitKey, uint32_t, CoordBitKeyHash> coord_to_parent_vid;
    coord_to_parent_vid.reserve(static_cast<size_t>(n_nodes) * 2u);
    for (uint32_t v = 0; v < n_nodes; ++v) {
        const double coords[3] = {
            parent_state.nodes_xyz[3u * v + 0u],
            parent_state.nodes_xyz[3u * v + 1u],
            parent_state.nodes_xyz[3u * v + 2u],
        };
        parent->AddVertex(coords);
        coord_to_parent_vid[make_coord_bit_key(coords[0], coords[1], coords[2])] = v;
    }

    std::vector<uint8_t> elem_is_fm(n_elems, 0u);
    std::vector<uint8_t> elem_is_mech(n_elems, 0u);
    std::vector<uint8_t> parent_vertex_in_mech(n_nodes, 0u);
    uint64_t total_fm = 0u;
    uint64_t total_mech = 0u;

    for (uint32_t e = 0; e < n_elems; ++e) {
        const uint32_t marker = (e < parent_state.cell_markers.size()) ? parent_state.cell_markers[e] : 1u;
        const bool is_mech = (mech_marker_set.find(marker) != mech_marker_set.end());
        const bool is_fm = is_mech && (fm_region_markers.empty()
            ? (marker != 0u)
            : (fm_region_markers.find(marker) != fm_region_markers.end()));
        const int attr = is_mech ? static_cast<int>(marker) : parent_air_attribute;

        elem_is_mech[e] = is_mech ? 1u : 0u;
        elem_is_fm[e] = is_fm ? 1u : 0u;
        if (is_mech) ++total_mech;
        if (is_fm) ++total_fm;

        const uint32_t start = parent_state.cell_offsets[e];
        const uint32_t end = parent_state.cell_offsets[e + 1u];
        const uint32_t type = parent_state.cell_types[e];
        if (is_mech) {
            if (type == FULLMAG_FEM_CELL_PYRAMID5) {
                error = "partition_multidomain_mesh_parmetis_ncon3: Pyramid5 cannot be mechanical";
                return false;
            }
            for (uint32_t c = start; c < end; ++c) {
                parent_vertex_in_mech[parent_state.cell_nodes[c]] = 1u;
            }
        }

        int v_buf[8] = {};
        const uint32_t arity = end - start;
        for (uint32_t k = 0; k < arity && k < 8u; ++k) {
            v_buf[k] = static_cast<int>(parent_state.cell_nodes[start + k]);
        }
        switch (type) {
            case FULLMAG_FEM_CELL_TET4: parent->AddTet(v_buf, attr); break;
            case FULLMAG_FEM_CELL_PRISM6: parent->AddWedge(v_buf, attr); break;
            case FULLMAG_FEM_CELL_PYRAMID5: parent->AddPyramid(v_buf, attr); break;
            case FULLMAG_FEM_CELL_HEX8: parent->AddHex(v_buf, attr); break;
            default:
                error = "partition_multidomain_mesh_parmetis_ncon3: unsupported cell type";
                return false;
        }
    }

    if (total_mech == 0u) {
        error = "partition_multidomain_mesh_parmetis_ncon3: mesh contains 0 mechanical elements";
        return false;
    }

    // Record parent facet metadata (including MATERIAL_INTERFACE facets) for distributed FaceKey reconstruction.
    struct ParentFacetMeta {
        uint32_t role = FULLMAG_FEM_FACET_ROLE_EXTERIOR;
        uint32_t marker = 1u;
    };
    std::unordered_map<MechanicalFaceKey, ParentFacetMeta, MechanicalFaceKeyHash> parent_facet_table;
    parent_facet_table.reserve(parent_state.facet_types.size() * 2u + 1u);
    for (uint32_t f = 0; f < parent_state.facet_types.size(); ++f) {
        const uint32_t start = parent_state.facet_offsets[f];
        const uint32_t end = parent_state.facet_offsets[f + 1u];
        const uint8_t arity = static_cast<uint8_t>(end - start);
        if (arity != 3u && arity != 4u) continue;
        uint32_t fnodes[4] = {0u, 0u, 0u, 0u};
        for (uint8_t k = 0; k < arity; ++k) fnodes[k] = parent_state.facet_nodes[start + k];
        const uint32_t role = (f < parent_state.facet_roles.size())
            ? parent_state.facet_roles[f]
            : FULLMAG_FEM_FACET_ROLE_EXTERIOR;
        const uint32_t fmarker = (f < parent_state.facet_markers.size() && parent_state.facet_markers[f] != 0u)
            ? parent_state.facet_markers[f]
            : 1u;
        parent_facet_table[make_mechanical_face_key(fnodes, arity)] = {role, fmarker};

        if (role == FULLMAG_FEM_FACET_ROLE_EXTERIOR) {
            int bv[4] = {
                static_cast<int>(fnodes[0]), static_cast<int>(fnodes[1]),
                static_cast<int>(fnodes[2]), static_cast<int>(fnodes[3]),
            };
            if (arity == 3u) parent->AddBdrTriangle(bv, static_cast<int>(fmarker));
            else parent->AddBdrQuad(bv, static_cast<int>(fmarker));
        }
    }
    parent->FinalizeMesh(1, true);

    // 2. Build face-adjacency dual graph of parent mesh with adjwgt = 50 on Gamma_{FM/NM}!
    std::unordered_map<MechanicalFaceKey, uint32_t, MechanicalFaceKeyHash> face_first_owner;
    face_first_owner.reserve(static_cast<size_t>(n_elems) * 4u);
    std::unordered_map<MechanicalFaceKey, uint8_t, MechanicalFaceKeyHash> mech_face_incidence;
    mech_face_incidence.reserve(static_cast<size_t>(n_elems) * 2u);

    std::vector<std::vector<std::pair<uint32_t, int>>> adj(n_elems);
    std::vector<std::pair<uint32_t, uint32_t>> fm_nm_interface_edges;
    std::vector<MechanicalFaceKey> local_faces;
    local_faces.reserve(6u);

    for (uint32_t e = 0; e < n_elems; ++e) {
        const uint32_t start = parent_state.cell_offsets[e];
        const uint32_t type = parent_state.cell_types[e];
        enumerate_cell_face_keys(type, &parent_state.cell_nodes[start], local_faces);
        for (const auto &fk : local_faces) {
            if (elem_is_mech[e] != 0u) {
                uint8_t &cnt = mech_face_incidence[fk];
                if (cnt < 2u) ++cnt;
            }
            auto it = face_first_owner.find(fk);
            if (it == face_first_owner.end()) {
                face_first_owner.emplace(fk, e);
            } else {
                const uint32_t nb = it->second;
                if (nb == e) continue;
                const bool e_fm = (elem_is_fm[e] != 0u);
                const bool nb_fm = (elem_is_fm[nb] != 0u);
                const bool e_nm = (elem_is_mech[e] != 0u) && !e_fm;
                const bool nb_nm = (elem_is_mech[nb] != 0u) && !nb_fm;
                const bool is_fm_nm_interface = (e_fm && nb_nm) || (nb_fm && e_nm);
                const int w = is_fm_nm_interface ? 50 : 1;
                adj[e].emplace_back(nb, w);
                adj[nb].emplace_back(e, w);
                if (is_fm_nm_interface) {
                    fm_nm_interface_edges.emplace_back(e, nb);
                }
            }
        }
    }
    out_result.interface_faces_total = static_cast<int64_t>(fm_nm_interface_edges.size());

    // 3. Multi-constraint ParMETIS_V3_PartKway (ncon = 3: w_FM, w_mech, w_demag)
    //    with positive base weight 1 and scaled active weights so non-members contribute < 0.1%!
    out_result.global_element_part.assign(n_elems, 0);
    if (mpi_size > 1) {
#if !defined(FULLMAG_FEM_HAS_PARMETIS) || !FULLMAG_FEM_HAS_PARMETIS
        error = "partition_multidomain_mesh_parmetis_ncon3: libfullmag_fem built without ParMETIS";
        return false;
#else
        if (static_cast<int>(n_elems) < mpi_size) {
            error = "partition_multidomain_mesh_parmetis_ncon3: fewer elements than MPI ranks";
            return false;
        }
        auto compute_active_weight = [&](uint64_t n_sub, int order_mult) -> idx_t {
            if (n_sub == 0u) return static_cast<idx_t>(1000 * order_mult);
            const uint64_t ratio = (static_cast<uint64_t>(n_elems) + n_sub - 1u) / n_sub;
            const uint64_t desired = 1000ull * static_cast<uint64_t>(order_mult) * std::max<uint64_t>(1ull, ratio);
            const uint64_t safe_cap =
                static_cast<uint64_t>(std::numeric_limits<int32_t>::max() / 8) / std::max<uint64_t>(1ull, n_sub);
            return static_cast<idx_t>(std::max<uint64_t>(1000ull, std::min(desired, safe_cap)));
        };

        const idx_t w_fm_active = compute_active_weight(total_fm, 1);
        const idx_t w_mech_active = compute_active_weight(total_mech, displacement_fe_order == 2 ? 4 : 1);
        const idx_t w_demag_active = static_cast<idx_t>(1000 * (demag_fe_order == 2 ? 4 : 1));

        std::vector<idx_t> vtxdist(static_cast<size_t>(mpi_size) + 1u, 0);
        const uint32_t base_cnt = n_elems / static_cast<uint32_t>(mpi_size);
        const uint32_t rem_cnt = n_elems % static_cast<uint32_t>(mpi_size);
        for (int r = 0; r < mpi_size; ++r) {
            vtxdist[static_cast<size_t>(r) + 1u] =
                vtxdist[static_cast<size_t>(r)] + static_cast<idx_t>(base_cnt + (r < static_cast<int>(rem_cnt) ? 1u : 0u));
        }

        const idx_t v_begin = vtxdist[static_cast<size_t>(mpi_rank)];
        const idx_t v_end = vtxdist[static_cast<size_t>(mpi_rank) + 1u];
        const idx_t n_loc = v_end - v_begin;

        std::vector<idx_t> xadj(static_cast<size_t>(n_loc) + 1u, 0);
        std::vector<idx_t> adjncy;
        std::vector<idx_t> adjwgt;
        std::vector<idx_t> vwgt(static_cast<size_t>(n_loc) * 3u, 1);

        for (idx_t li = 0; li < n_loc; ++li) {
            const uint32_t e = static_cast<uint32_t>(v_begin + li);
            xadj[static_cast<size_t>(li)] = static_cast<idx_t>(adjncy.size());
            vwgt[static_cast<size_t>(li) * 3u + 0u] = (elem_is_fm[e] != 0u) ? w_fm_active : 1;
            vwgt[static_cast<size_t>(li) * 3u + 1u] = (elem_is_mech[e] != 0u) ? w_mech_active : 1;
            vwgt[static_cast<size_t>(li) * 3u + 2u] = w_demag_active;
            for (const auto &nb : adj[e]) {
                adjncy.push_back(static_cast<idx_t>(nb.first));
                adjwgt.push_back(static_cast<idx_t>(nb.second));
            }
        }
        xadj[static_cast<size_t>(n_loc)] = static_cast<idx_t>(adjncy.size());

        idx_t wgtflag = 3; // Both vertex weights (vwgt) and edge weights (adjwgt)
        idx_t numflag = 0; // 0-based C indexing
        idx_t ncon = 3;
        idx_t nparts = static_cast<idx_t>(mpi_size);
        std::vector<real_t> tpwgts(static_cast<size_t>(nparts * ncon), static_cast<real_t>(1.0 / mpi_size));
        real_t ubvec[3] = {
            static_cast<real_t>(1.03f),
            static_cast<real_t>(1.03f),
            static_cast<real_t>(1.05f),
        };
        idx_t options[3] = {1, 0, 42}; // Explicit options, debug=0, deterministic seed=42
        idx_t edgecut = 0;
        std::vector<idx_t> part_loc(static_cast<size_t>(n_loc), static_cast<idx_t>(mpi_rank));

        MPI_Comm pm_comm;
        MPI_Comm_dup(comm, &pm_comm);
        const int pm_rc = ParMETIS_V3_PartKway(
            vtxdist.data(),
            xadj.data(),
            adjncy.data(),
            vwgt.data(),
            adjwgt.data(),
            &wgtflag,
            &numflag,
            &ncon,
            &nparts,
            tpwgts.data(),
            ubvec,
            options,
            &edgecut,
            part_loc.data(),
            &pm_comm);
        if (pm_rc != METIS_OK) {
            MPI_Comm_free(&pm_comm);
            error = "ParMETIS_V3_PartKway (ncon=3) failed with rc=" + std::to_string(pm_rc);
            return false;
        }

        // ParMETIS ubvec bounds only max_r W_c(r) <= 1.03*avg, which can allow one rank to be
        // underloaded by up to -3*(0.03) = -9%. Check exact min/max balance and run one
        // ParMETIS_V3_RefineKway tightening pass if any rank deviates > 3% on FM or Mech!
        {
            std::vector<int64_t> loc_fm(static_cast<size_t>(mpi_size), 0);
            std::vector<int64_t> loc_mc(static_cast<size_t>(mpi_size), 0);
            for (idx_t li = 0; li < n_loc; ++li) {
                const uint32_t e = static_cast<uint32_t>(v_begin + li);
                const int r = static_cast<int>(part_loc[static_cast<size_t>(li)]);
                if (r >= 0 && r < mpi_size) {
                    if (elem_is_fm[e] != 0u) loc_fm[static_cast<size_t>(r)] += 1;
                    if (elem_is_mech[e] != 0u) loc_mc[static_cast<size_t>(r)] += 1;
                }
            }
            std::vector<int64_t> glob_fm(static_cast<size_t>(mpi_size), 0);
            std::vector<int64_t> glob_mc(static_cast<size_t>(mpi_size), 0);
            MPI_Allreduce(loc_fm.data(), glob_fm.data(), mpi_size, MPI_INT64_T, MPI_SUM, pm_comm);
            MPI_Allreduce(loc_mc.data(), glob_mc.data(), mpi_size, MPI_INT64_T, MPI_SUM, pm_comm);
            const double avg_fm = static_cast<double>(total_fm) / static_cast<double>(mpi_size);
            const double avg_mc = static_cast<double>(total_mech) / static_cast<double>(mpi_size);
            double dev = 0.0;
            for (int r = 0; r < mpi_size; ++r) {
                if (avg_fm > 0.0) {
                    dev = std::max(dev, std::abs(static_cast<double>(glob_fm[static_cast<size_t>(r)]) - avg_fm) / avg_fm);
                }
                if (avg_mc > 0.0) {
                    dev = std::max(dev, std::abs(static_cast<double>(glob_mc[static_cast<size_t>(r)]) - avg_mc) / avg_mc);
                }
            }
            if (dev > 0.03) {
                real_t tight_ubvec[3] = {
                    static_cast<real_t>(1.012f),
                    static_cast<real_t>(1.012f),
                    static_cast<real_t>(1.04f),
                };
                for (idx_t trial_seed : {static_cast<idx_t>(101), static_cast<idx_t>(202), static_cast<idx_t>(303)}) {
                    idx_t trial_opts[3] = {1, 0, trial_seed};
                    idx_t trial_edgecut = 0;
                    std::vector<idx_t> trial_part(static_cast<size_t>(n_loc), static_cast<idx_t>(mpi_rank));
                    const int trial_rc = ParMETIS_V3_PartKway(
                        vtxdist.data(),
                        xadj.data(),
                        adjncy.data(),
                        vwgt.data(),
                        adjwgt.data(),
                        &wgtflag,
                        &numflag,
                        &ncon,
                        &nparts,
                        tpwgts.data(),
                        tight_ubvec,
                        trial_opts,
                        &trial_edgecut,
                        trial_part.data(),
                        &pm_comm);
                    if (trial_rc != METIS_OK) {
                        continue;
                    }
                    std::fill(loc_fm.begin(), loc_fm.end(), 0);
                    std::fill(loc_mc.begin(), loc_mc.end(), 0);
                    for (idx_t li = 0; li < n_loc; ++li) {
                        const uint32_t e = static_cast<uint32_t>(v_begin + li);
                        const int r = static_cast<int>(trial_part[static_cast<size_t>(li)]);
                        if (r >= 0 && r < mpi_size) {
                            if (elem_is_fm[e] != 0u) loc_fm[static_cast<size_t>(r)] += 1;
                            if (elem_is_mech[e] != 0u) loc_mc[static_cast<size_t>(r)] += 1;
                        }
                    }
                    MPI_Allreduce(loc_fm.data(), glob_fm.data(), mpi_size, MPI_INT64_T, MPI_SUM, pm_comm);
                    MPI_Allreduce(loc_mc.data(), glob_mc.data(), mpi_size, MPI_INT64_T, MPI_SUM, pm_comm);
                    double trial_dev = 0.0;
                    for (int r = 0; r < mpi_size; ++r) {
                        if (avg_fm > 0.0) {
                            trial_dev = std::max(trial_dev, std::abs(static_cast<double>(glob_fm[static_cast<size_t>(r)]) - avg_fm) / avg_fm);
                        }
                        if (avg_mc > 0.0) {
                            trial_dev = std::max(trial_dev, std::abs(static_cast<double>(glob_mc[static_cast<size_t>(r)]) - avg_mc) / avg_mc);
                        }
                    }
                    if (trial_dev < dev) {
                        part_loc = std::move(trial_part);
                        edgecut = trial_edgecut;
                        dev = trial_dev;
                        if (dev <= 0.03) {
                            break;
                        }
                    }
                }
            }
        }
        MPI_Comm_free(&pm_comm);
        out_result.edgecut = static_cast<int64_t>(edgecut);

        // Gather global partitioning array to all ranks for mfem::ParMesh(comm, mesh, part).
        std::vector<int> part_loc_int(static_cast<size_t>(n_loc), 0);
        for (idx_t li = 0; li < n_loc; ++li) {
            part_loc_int[static_cast<size_t>(li)] = static_cast<int>(part_loc[static_cast<size_t>(li)]);
        }
        std::vector<int> rcounts(static_cast<size_t>(mpi_size), 0);
        std::vector<int> rdispls(static_cast<size_t>(mpi_size), 0);
        for (int r = 0; r < mpi_size; ++r) {
            rcounts[static_cast<size_t>(r)] = static_cast<int>(vtxdist[static_cast<size_t>(r) + 1u] - vtxdist[static_cast<size_t>(r)]);
            rdispls[static_cast<size_t>(r)] = static_cast<int>(vtxdist[static_cast<size_t>(r)]);
        }
        MPI_Allgatherv(
            part_loc_int.data(),
            static_cast<int>(n_loc),
            MPI_INT,
            out_result.global_element_part.data(),
            rcounts.data(),
            rdispls.data(),
            MPI_INT,
            comm);
#endif
    }

    // Compute exact per-rank FM, mechanical, and total element balance + Gamma_{FM/NM} cut count!
    out_result.rank_fm_elems.assign(static_cast<size_t>(mpi_size), 0);
    out_result.rank_mech_elems.assign(static_cast<size_t>(mpi_size), 0);
    out_result.rank_total_elems.assign(static_cast<size_t>(mpi_size), 0);
    for (uint32_t e = 0; e < n_elems; ++e) {
        const int r = out_result.global_element_part[e];
        if (r < 0 || r >= mpi_size) {
            error = "partition_multidomain_mesh_parmetis_ncon3: invalid partition rank";
            return false;
        }
        out_result.rank_total_elems[static_cast<size_t>(r)] += 1;
        if (elem_is_mech[e] != 0u) out_result.rank_mech_elems[static_cast<size_t>(r)] += 1;
        if (elem_is_fm[e] != 0u) out_result.rank_fm_elems[static_cast<size_t>(r)] += 1;
    }
    int64_t iface_cut = 0;
    for (const auto &edge : fm_nm_interface_edges) {
        if (out_result.global_element_part[edge.first] != out_result.global_element_part[edge.second]) {
            ++iface_cut;
        }
    }
    out_result.interface_faces_cut = iface_cut;

    const double ideal_fm = static_cast<double>(total_fm) / static_cast<double>(mpi_size);
    const double ideal_mech = static_cast<double>(total_mech) / static_cast<double>(mpi_size);
    double max_fm_dev = 0.0;
    double max_mech_dev = 0.0;
    for (int r = 0; r < mpi_size; ++r) {
        if (ideal_fm > 0.0) {
            max_fm_dev = std::max(
                max_fm_dev,
                std::abs(static_cast<double>(out_result.rank_fm_elems[static_cast<size_t>(r)]) - ideal_fm) / ideal_fm);
        }
        if (ideal_mech > 0.0) {
            max_mech_dev = std::max(
                max_mech_dev,
                std::abs(static_cast<double>(out_result.rank_mech_elems[static_cast<size_t>(r)]) - ideal_mech) / ideal_mech);
        }
    }
    out_result.fm_max_rel_dev = max_fm_dev;
    out_result.mech_max_rel_dev = max_mech_dev;

    // 4. Construct mfem::ParMesh with exact ncon=3 partitioning and extract ParSubMesh::CreateFromDomain!
    out_result.serial_parent_mesh = std::move(parent);
    out_result.par_parent_mesh = std::make_unique<mfem::ParMesh>(
        comm, *out_result.serial_parent_mesh, out_result.global_element_part.data());

    mfem::Array<int> mech_domain_attrs;
    mech_domain_attrs.Reserve(static_cast<int>(mech_marker_set.size()));
    for (uint32_t m : mech_marker_set) {
        mech_domain_attrs.Append(static_cast<int>(m));
    }
    out_result.par_mech_submesh = std::make_unique<mfem::ParSubMesh>(
        mfem::ParSubMesh::CreateFromDomain(*out_result.par_parent_mesh, mech_domain_attrs));

    if (!fm_region_markers.empty()) {
        mfem::Array<int> fm_domain_attrs;
        fm_domain_attrs.Reserve(static_cast<int>(fm_region_markers.size()));
        for (uint32_t m : fm_region_markers) {
            fm_domain_attrs.Append(static_cast<int>(m));
        }
        out_result.par_fm_submesh = std::make_unique<mfem::ParSubMesh>(
            mfem::ParSubMesh::CreateFromDomain(*out_result.par_parent_mesh, fm_domain_attrs));
    }

    // 5. Distributed verification across all ranks:
    //    - 0 Pyramid5 in par_mech_submesh,
    //    - 0 air-only vertices in par_mech_submesh,
    //    - exact distributed FaceKey boundary attribute reconstruction!
    const mfem::ParSubMesh &psub = *out_result.par_mech_submesh;
    const mfem::ParMesh &ppar = *out_result.par_parent_mesh;
    const mfem::Array<int> &sub_v2p = psub.GetParentVertexIDMap();

    int64_t local_pyramids = 0;
    for (int e = 0; e < psub.GetNE(); ++e) {
        if (psub.GetElementType(e) == mfem::Element::PYRAMID) {
            ++local_pyramids;
        }
    }

    int64_t local_air_verts = 0;
    std::vector<uint32_t> sub_v_to_global_parent(static_cast<size_t>(psub.GetNV()), UINT32_MAX);
    for (int sv = 0; sv < psub.GetNV(); ++sv) {
        const int pv = sub_v2p[sv];
        const double *crd = ppar.GetVertex(pv);
        auto it = coord_to_parent_vid.find(make_coord_bit_key(crd[0], crd[1], crd[2]));
        if (it == coord_to_parent_vid.end()) {
            ++local_air_verts;
            continue;
        }
        const uint32_t gvid = it->second;
        sub_v_to_global_parent[static_cast<size_t>(sv)] = gvid;
        if (parent_vertex_in_mech[gvid] == 0u) {
            ++local_air_verts;
        }
    }

    int64_t expected_mech_bdr_count = 0;
    for (const auto &kv : mech_face_incidence) {
        if (kv.second == 1u) {
            ++expected_mech_bdr_count;
        }
    }

    int64_t local_reconstructed_ifaces = 0;
    int64_t local_facekey_mismatches = 0;
    int64_t local_bdr_faces = 0;
    mfem::Array<int> bverts;
    for (int be = 0; be < psub.GetNBE(); ++be) {
        ++local_bdr_faces;
        psub.GetBdrElementVertices(be, bverts);
        const uint8_t arity = static_cast<uint8_t>(bverts.Size());
        if (arity != 3u && arity != 4u) {
            ++local_facekey_mismatches;
            continue;
        }
        uint32_t gnodes[4] = {0u, 0u, 0u, 0u};
        bool ok_v = true;
        for (uint8_t k = 0; k < arity; ++k) {
            const uint32_t gv = sub_v_to_global_parent[static_cast<size_t>(bverts[k])];
            if (gv == UINT32_MAX) {
                ok_v = false;
                break;
            }
            gnodes[k] = gv;
        }
        if (!ok_v) {
            ++local_facekey_mismatches;
            continue;
        }
        const MechanicalFaceKey fk = make_mechanical_face_key(gnodes, arity);
        auto inc_it = mech_face_incidence.find(fk);
        if (inc_it == mech_face_incidence.end() || inc_it->second != 1u) {
            ++local_facekey_mismatches;
            continue;
        }
        if (!parent_facet_table.empty()) {
            auto it = parent_facet_table.find(fk);
            if (it != parent_facet_table.end()) {
                const int expected_attr = static_cast<int>(it->second.marker);
                if (expected_attr <= 0) {
                    ++local_facekey_mismatches;
                    continue;
                }
                if (it->second.role == FULLMAG_FEM_FACET_ROLE_EXTERIOR) {
                    const int existing_attr = psub.GetBdrAttribute(be);
                    if (existing_attr != expected_attr) {
                        ++local_facekey_mismatches;
                    }
                } else {
                    out_result.par_mech_submesh->SetBdrAttribute(be, expected_attr);
                    if (it->second.role == FULLMAG_FEM_FACET_ROLE_MATERIAL_INTERFACE) {
                        ++local_reconstructed_ifaces;
                    }
                }
            } else {
                // Boundary/interface facet on ParSubMesh is missing from parent_facet_table!
                ++local_facekey_mismatches;
            }
        }
    }
    out_result.par_mech_submesh->SetAttributes();

    int64_t local_checks[5] = {
        local_pyramids,
        local_air_verts,
        local_reconstructed_ifaces,
        local_facekey_mismatches,
        local_bdr_faces,
    };
    int64_t global_checks[5] = {0, 0, 0, 0, 0};
    MPI_Allreduce(local_checks, global_checks, 5, MPI_INT64_T, MPI_SUM, comm);

    out_result.par_submesh_pyramid5_count = global_checks[0];
    out_result.par_submesh_air_only_vertex_count = global_checks[1];
    out_result.reconstructed_interface_face_count = global_checks[2];
    out_result.facekey_mismatch_count =
        global_checks[3] + std::abs(global_checks[4] - expected_mech_bdr_count);

    if (out_result.par_submesh_pyramid5_count != 0 ||
        out_result.par_submesh_air_only_vertex_count != 0 ||
        out_result.facekey_mismatch_count != 0) {
        error = "partition_multidomain_mesh_parmetis_ncon3: ParSubMesh hygiene check failed (pyramids=" +
                std::to_string(out_result.par_submesh_pyramid5_count) + ", air_verts=" +
                std::to_string(out_result.par_submesh_air_only_vertex_count) + ", facekey_mismatches=" +
                std::to_string(out_result.facekey_mismatch_count) + ")";
        return false;
    }
    return true;
}

#endif // MFEM_USE_MPI

#endif // FULLMAG_HAS_MFEM_STACK

} // namespace fullmag::fem
