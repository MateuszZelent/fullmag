#include "cpu/frequency_domain/magnon_polaron/magnon_polaron_pencil.hpp"
#include "cpu/mfem/mechanics/piezo_operators.hpp"

#include <algorithm>
#include <cmath>
#include <limits>
#include <numeric>
#include <queue>
#include <set>

namespace fullmag::fem::magnon_polaron {

namespace {

inline double dot3(const Vec3 &a, const Vec3 &b) noexcept {
    return a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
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

inline Vec3 normalize3(const Vec3 &a) noexcept {
    const double n = norm3(a);
    if (n <= 0.0) {
        return {0.0, 0.0, 1.0};
    }
    return {a[0] / n, a[1] / n, a[2] / n};
}

inline Vec3 mat3_vec(const Mat3 &A, const Vec3 &v) noexcept {
    return {
        A[0][0] * v[0] + A[0][1] * v[1] + A[0][2] * v[2],
        A[1][0] * v[0] + A[1][1] * v[1] + A[1][2] * v[2],
        A[2][0] * v[0] + A[2][1] * v[1] + A[2][2] * v[2],
    };
}


inline Mat3 unpack_voigt_symmetric(const Vec6 &s) noexcept {
    // Voigt ordering: [0]=xx, [1]=yy, [2]=zz, [3]=yz, [4]=xz, [5]=xy
    return {{
        {s[0], s[5], s[4]},
        {s[5], s[1], s[3]},
        {s[4], s[3], s[2]},
    }};
}

inline Mat3 reconstruct_disp_grad_lab(const Vec6 &eps_voigt_lab, const Vec3 &theta_lab) noexcept {
    // Reconstruct full displacement gradient G_ij = eps_ij + omega_ij from
    // engineering Voigt strain [xx, yy, zz, 2*yz, 2*xz, 2*xy] and axial rotation theta = 0.5*curl(u).
    const Mat3 omega = axial_theta_to_omega_tensor(theta_lab);
    return {{
        {eps_voigt_lab[0] + omega[0][0], 0.5 * eps_voigt_lab[5] + omega[0][1], 0.5 * eps_voigt_lab[4] + omega[0][2]},
        {0.5 * eps_voigt_lab[5] + omega[1][0], eps_voigt_lab[1] + omega[1][1], 0.5 * eps_voigt_lab[3] + omega[1][2]},
        {0.5 * eps_voigt_lab[4] + omega[2][0], 0.5 * eps_voigt_lab[3] + omega[2][1], eps_voigt_lab[2] + omega[2][2]},
    }};
}

inline Vec3 compute_shape_tilt_s(const Vec3 &n0, const Mat3 &grad_u) noexcept {
    // s = -P_perp (G^T n0)
    const Vec3 g_n{
        grad_u[0][0] * n0[0] + grad_u[1][0] * n0[1] + grad_u[2][0] * n0[2],
        grad_u[0][1] * n0[0] + grad_u[1][1] * n0[1] + grad_u[2][1] * n0[2],
        grad_u[0][2] * n0[0] + grad_u[1][2] * n0[1] + grad_u[2][2] * n0[2],
    };
    const double gn_dot_n0 = dot3(g_n, n0);
    return {
        -(g_n[0] - gn_dot_n0 * n0[0]),
        -(g_n[1] - gn_dot_n0 * n0[1]),
        -(g_n[2] - gn_dot_n0 * n0[2]),
    };
}

Mat3 evaluate_d2_e_shape_dm2(const ElasticRegionMaterial &mat, const Mat3 &grad_u0) noexcept {
    Mat3 h{};
    if (!mat.is_ferromagnet || !mat.include_shape_rotation || !(mat.ms_a_m > 0.0)) {
        return h;
    }
    const Vec3 &n0 = mat.shape_normal_lab;
    const Vec3 s0 = compute_shape_tilt_s(n0, grad_u0);
    const double s0_sq = dot3(s0, s0);
    if (s0_sq == 0.0 && s0[0] == 0.0 && s0[1] == 0.0 && s0[2] == 0.0) {
        return h;
    }
    const double e_d = kMu0 * mat.ms_a_m * mat.ms_a_m;
    // d^2(e_shape^def)/(dm dm) = mu0*Ms^2 * [n0 s0^T + s0 n0^T + s0 s0^T - ||s0||^2 n0 n0^T]
    for (int p = 0; p < 3; ++p) {
        for (int q = 0; q < 3; ++q) {
            h[p][q] = e_d * (n0[p] * s0[q] + s0[p] * n0[q] + s0[p] * s0[q] - s0_sq * n0[p] * n0[q]);
        }
    }
    return h;
}

inline double l2_norm_complex(const std::vector<Complex> &v) noexcept {
    double acc = 0.0;
    for (const auto &c : v) {
        acc += std::norm(c);
    }
    return std::sqrt(acc);
}

double block_rel_residual(double res_norm, double active_terms_norm, double coupled_row_scale) noexcept {
    if (!std::isfinite(res_norm) || !std::isfinite(active_terms_norm) || !std::isfinite(coupled_row_scale))
        return std::numeric_limits<double>::infinity();
    constexpr double eps_min = 1.0e-30;
    const double threshold = 1.0e-12 * coupled_row_scale;
    if (coupled_row_scale > eps_min && active_terms_norm <= threshold && res_norm <= threshold)
        return res_norm / (coupled_row_scale + eps_min);
    return res_norm / (active_terms_norm + eps_min);
}

inline ComplexCsrMatrix scale_csr(const ComplexCsrMatrix &in, Complex factor) {
    ComplexCsrMatrix out = in;
    for (auto &v : out.values) {
        v *= factor;
    }
    return out;
}

/// Union-Find for periodic vertex equivalence classes.
struct DisjointSet {
    std::vector<int> parent;
    explicit DisjointSet(int n) : parent(static_cast<size_t>(n)) {
        std::iota(parent.begin(), parent.end(), 0);
    }
    int find(int x) {
        while (parent[static_cast<size_t>(x)] != x) {
            parent[static_cast<size_t>(x)] =
                parent[static_cast<size_t>(parent[static_cast<size_t>(x)])];
            x = parent[static_cast<size_t>(x)];
        }
        return x;
    }
    void unite(int a, int b) {
        a = find(a);
        b = find(b);
        if (a != b) {
            if (a < b) {
                parent[static_cast<size_t>(b)] = a;
            } else {
                parent[static_cast<size_t>(a)] = b;
            }
        }
    }
};

#if FULLMAG_HAS_MFEM_STACK

std::array<Mat3, 3> evaluate_d_sigma_shape_dm(
    const ElasticRegionMaterial &mat,
    const Vec3 &m0,
    const Mat3 &grad_u0) noexcept
{
    std::array<Mat3, 3> out{};
    if (!mat.is_ferromagnet || !mat.include_shape_rotation || !(mat.ms_a_m > 0.0)) {
        return out;
    }
    const Vec3 &n0 = mat.shape_normal_lab;
    const Vec3 s0 = compute_shape_tilt_s(n0, grad_u0);
    const double e_d = kMu0 * mat.ms_a_m * mat.ms_a_m;
    const double m_n = dot3(m0, n0);
    const Vec3 m_perp{
        m0[0] - m_n * n0[0],
        m0[1] - m_n * n0[1],
        m0[2] - m_n * n0[2],
    };
    const double m_s0 = dot3(m0, s0);

    // sigma_shape[beta][gamma] = -n0[beta] * p_shape[gamma],
    // p_shape[gamma] = e_d * [(m_n + m.s0) * m_perp[gamma] - m_n^2 * s0[gamma]]
    // => dp_shape[gamma]/dm_r = e_d * [(n0[r] + s0[r])*m_perp[gamma]
    //                                  + (m_n + m.s0)*P_perp[gamma][r]
    //                                  - 2*m_n*n0[r]*s0[gamma]]
    // Contracting d_sigma_shape_dm[r][beta][gamma] with (D_k phi_j)[gamma] reproduces exactly
    //   mu0*Ms^2 * [m_n*P_perp + n0*m_perp^T + (m.s0)*P_perp + s0*m_perp^T - 2*m_n*n0*s0^T] * B_s(k).
    for (int r = 0; r < 3; ++r) {
        for (int gamma = 0; gamma < 3; ++gamma) {
            const double p_perp_gr = ((gamma == r) ? 1.0 : 0.0) - n0[gamma] * n0[r];
            const double dp_dm = e_d * (
                (n0[r] + s0[r]) * m_perp[gamma] +
                (m_n + m_s0) * p_perp_gr -
                2.0 * m_n * n0[r] * s0[gamma]);
            for (int beta = 0; beta < 3; ++beta) {
                out[static_cast<size_t>(r)][beta][gamma] = -n0[beta] * dp_dm;
            }
        }
    }
    return out;
}

/// Build periodic vertex equivalence map for any mfem::Mesh (2D or 3D).
/// Returns reduced_node_count and fills node_to_reduced[n_verts].
int build_periodic_vertex_map(
    const mfem::Mesh &mesh,
    uint32_t periodic_axis_mask,
    std::vector<int> &node_to_reduced)
{
    const int n_verts = mesh.GetNV();
    const int sdim = mesh.SpaceDimension();
    node_to_reduced.resize(static_cast<size_t>(n_verts));
    if (periodic_axis_mask == 0u || n_verts == 0) {
        std::iota(node_to_reduced.begin(), node_to_reduced.end(), 0);
        return n_verts;
    }

    std::array<double, 3> bmin{{1e300, 1e300, 1e300}};
    std::array<double, 3> bmax{{-1e300, -1e300, -1e300}};
    for (int v = 0; v < n_verts; ++v) {
        const double *c = mesh.GetVertex(v);
        for (int d = 0; d < sdim && d < 3; ++d) {
            bmin[static_cast<size_t>(d)] = std::min(bmin[static_cast<size_t>(d)], c[d]);
            bmax[static_cast<size_t>(d)] = std::max(bmax[static_cast<size_t>(d)], c[d]);
        }
    }
    std::array<double, 3> span{{0.0, 0.0, 0.0}};
    double max_span = 0.0;
    for (int d = 0; d < sdim && d < 3; ++d) {
        span[static_cast<size_t>(d)] = bmax[static_cast<size_t>(d)] - bmin[static_cast<size_t>(d)];
        max_span = std::max(max_span, span[static_cast<size_t>(d)]);
    }
    const double tol = std::max(1.0e-12 * max_span, 1.0e-15);

    // Map each vertex to its canonical wrapped coordinate tuple (quantized to tol)
    // so identification is O(N log N) even on large meshes!
    struct QuantKey {
        int64_t q[3];
        bool operator==(const QuantKey &o) const noexcept {
            return q[0] == o.q[0] && q[1] == o.q[1] && q[2] == o.q[2];
        }
    };
    struct QuantHash {
        size_t operator()(const QuantKey &k) const noexcept {
            uint64_t h = 1469598103934665603ull;
            for (int d = 0; d < 3; ++d) {
                h ^= static_cast<uint64_t>(k.q[d]);
                h *= 1099511628211ull;
            }
            return static_cast<size_t>(h);
        }
    };

    const double inv_bucket = (tol > 0.0) ? (1.0 / (10.0 * tol)) : 1.0e12;
    std::unordered_map<QuantKey, int, QuantHash> canonical_rep;
    canonical_rep.reserve(static_cast<size_t>(n_verts));
    int next_id = 0;

    for (int v = 0; v < n_verts; ++v) {
        const double *c = mesh.GetVertex(v);
        QuantKey key{{0, 0, 0}};
        for (int d = 0; d < sdim && d < 3; ++d) {
            double rel = c[d] - bmin[static_cast<size_t>(d)];
            if ((periodic_axis_mask & (1u << static_cast<uint32_t>(d))) != 0u &&
                span[static_cast<size_t>(d)] > tol) {
                // Wrap max face onto min face cleanly
                if (std::abs(rel - span[static_cast<size_t>(d)]) <= 4.0 * tol) {
                    rel = 0.0;
                }
            }
            key.q[d] = static_cast<int64_t>(std::llround(rel * inv_bucket));
        }
        auto it = canonical_rep.find(key);
        if (it == canonical_rep.end()) {
            canonical_rep.emplace(key, next_id);
            node_to_reduced[static_cast<size_t>(v)] = next_id;
            ++next_id;
        } else {
            node_to_reduced[static_cast<size_t>(v)] = it->second;
        }
    }
    return next_id;
}

int equivalence_root(std::vector<int> &parent, int item)
{
    int root = item;
    while (parent[static_cast<size_t>(root)] != root) {
        root = parent[static_cast<size_t>(root)];
    }
    while (parent[static_cast<size_t>(item)] != item) {
        const int next = parent[static_cast<size_t>(item)];
        parent[static_cast<size_t>(item)] = root;
        item = next;
    }
    return root;
}

void join_equivalence_classes(std::vector<int> &parent, int a, int b)
{
    const int root_a = equivalence_root(parent, a);
    const int root_b = equivalence_root(parent, b);
    if (root_a != root_b) parent[static_cast<size_t>(root_b)] = root_a;
}

bool same_equivalence_partition(
    const std::vector<int> &coordinate_classes,
    const std::vector<int> &explicit_classes,
    const char *space_name,
    std::string &error)
{
    if (coordinate_classes.size() != explicit_classes.size()) {
        error = std::string("NEP exact periodic quotient: ") + space_name +
                " coordinate and explicit class cardinalities differ";
        return false;
    }
    std::vector<int> coordinate_to_explicit(coordinate_classes.size(), -1);
    std::vector<int> explicit_to_coordinate(explicit_classes.size(), -1);
    for (size_t i = 0; i < coordinate_classes.size(); ++i) {
        const int coordinate_class = coordinate_classes[i];
        const int explicit_class = explicit_classes[i];
        if (coordinate_class < 0 || explicit_class < 0 ||
            static_cast<size_t>(coordinate_class) >= coordinate_to_explicit.size() ||
            static_cast<size_t>(explicit_class) >= explicit_to_coordinate.size()) {
            error = std::string("NEP exact periodic quotient: ") + space_name +
                    " contains an invalid class index";
            return false;
        }
        int &mapped_explicit = coordinate_to_explicit[static_cast<size_t>(coordinate_class)];
        if (mapped_explicit < 0) mapped_explicit = explicit_class;
        else if (mapped_explicit != explicit_class) {
            error = std::string("NEP exact periodic quotient: coordinate wrapping joins ") + space_name +
                    " DOFs absent from the explicit periodic-pair equivalence";
            return false;
        }
        int &mapped_coordinate = explicit_to_coordinate[static_cast<size_t>(explicit_class)];
        if (mapped_coordinate < 0) mapped_coordinate = coordinate_class;
        else if (mapped_coordinate != coordinate_class) {
            error = std::string("NEP exact periodic quotient: explicit periodic pairs identify ") + space_name +
                    " DOFs that the coordinate quotient leaves separate";
            return false;
        }
    }
    return true;
}

#endif // FULLMAG_HAS_MFEM_STACK

} // namespace

// ============================================================================
// ComplexCsrMatrix & ComplexCsrBuilder
// ============================================================================

void ComplexCsrMatrix::spmv(const std::vector<Complex> &x, std::vector<Complex> &y) const {
    y.assign(static_cast<size_t>(n_rows), Complex{0.0, 0.0});
    spmv_add(x, y, {1.0, 0.0});
}

void ComplexCsrMatrix::spmv_add(
    const std::vector<Complex> &x,
    std::vector<Complex> &y,
    Complex alpha) const
{
    if (static_cast<int>(y.size()) < n_rows) {
        y.resize(static_cast<size_t>(n_rows), Complex{0.0, 0.0});
    }
    for (int r = 0; r < n_rows; ++r) {
        Complex sum{0.0, 0.0};
        for (int k = row_offsets[static_cast<size_t>(r)];
             k < row_offsets[static_cast<size_t>(r + 1)]; ++k) {
            sum += values[static_cast<size_t>(k)] * x[static_cast<size_t>(col_indices[static_cast<size_t>(k)])];
        }
        y[static_cast<size_t>(r)] += alpha * sum;
    }
}

Complex ComplexCsrMatrix::quadratic_form(
    const std::vector<Complex> &x,
    const std::vector<Complex> &y) const
{
    Complex total{0.0, 0.0};
    for (int r = 0; r < n_rows; ++r) {
        Complex row_sum{0.0, 0.0};
        for (int k = row_offsets[static_cast<size_t>(r)];
             k < row_offsets[static_cast<size_t>(r + 1)]; ++k) {
            row_sum += values[static_cast<size_t>(k)] * y[static_cast<size_t>(col_indices[static_cast<size_t>(k)])];
        }
        total += std::conj(x[static_cast<size_t>(r)]) * row_sum;
    }
    return total;
}

double ComplexCsrMatrix::frobenius_norm() const noexcept {
    double acc = 0.0;
    for (const auto &v : values) {
        acc += std::norm(v);
    }
    return std::sqrt(acc);
}

ComplexCsrMatrix ComplexCsrMatrix::adjoint() const {
    ComplexCsrBuilder b(n_cols, n_rows);
    b.reserve(values.size());
    for (int r = 0; r < n_rows; ++r) {
        for (int k = row_offsets[static_cast<size_t>(r)];
             k < row_offsets[static_cast<size_t>(r + 1)]; ++k) {
            b.add(col_indices[static_cast<size_t>(k)], r, std::conj(values[static_cast<size_t>(k)]));
        }
    }
    return b.finalize(false);
}

double ComplexCsrMatrix::hermitian_rel_error() const {
    if (n_rows != n_cols) {
        return std::numeric_limits<double>::infinity();
    }
    const double fn = frobenius_norm();
    if (fn == 0.0) {
        return 0.0;
    }
    double diff2 = 0.0;
    for (int r = 0; r < n_rows; ++r) {
        for (int k = row_offsets[static_cast<size_t>(r)];
             k < row_offsets[static_cast<size_t>(r + 1)]; ++k) {
            const int c = col_indices[static_cast<size_t>(k)];
            const Complex v = values[static_cast<size_t>(k)];
            const int beg = row_offsets[static_cast<size_t>(c)];
            const int end = row_offsets[static_cast<size_t>(c + 1)];
            auto it = std::lower_bound(col_indices.begin() + beg, col_indices.begin() + end, r);
            const Complex opp = (it != col_indices.begin() + end && *it == r)
                ? values[static_cast<size_t>(it - col_indices.begin())]
                : Complex{0.0, 0.0};
            diff2 += std::norm(v - std::conj(opp));
        }
    }
    return std::sqrt(diff2) / fn;
}

double ComplexCsrMatrix::antihermitian_rel_error() const {
    if (n_rows != n_cols) {
        return std::numeric_limits<double>::infinity();
    }
    const double fn = frobenius_norm();
    if (fn == 0.0) {
        return 0.0;
    }
    double diff2 = 0.0;
    for (int r = 0; r < n_rows; ++r) {
        for (int k = row_offsets[static_cast<size_t>(r)];
             k < row_offsets[static_cast<size_t>(r + 1)]; ++k) {
            const int c = col_indices[static_cast<size_t>(k)];
            const Complex v = values[static_cast<size_t>(k)];
            const int beg = row_offsets[static_cast<size_t>(c)];
            const int end = row_offsets[static_cast<size_t>(c + 1)];
            auto it = std::lower_bound(col_indices.begin() + beg, col_indices.begin() + end, r);
            const Complex opp = (it != col_indices.begin() + end && *it == r)
                ? values[static_cast<size_t>(it - col_indices.begin())]
                : Complex{0.0, 0.0};
            diff2 += std::norm(v + std::conj(opp));
        }
    }
    return std::sqrt(diff2) / fn;
}

ComplexCsrMatrix ComplexCsrMatrix::extract_lower_triangle(bool ensure_explicit_diagonal) const {
    ComplexCsrBuilder b(n_rows, n_cols);
    b.reserve(values.size() / 2u + static_cast<size_t>(n_rows));
    for (int r = 0; r < n_rows; ++r) {
        for (int k = row_offsets[static_cast<size_t>(r)];
             k < row_offsets[static_cast<size_t>(r + 1)]; ++k) {
            const int c = col_indices[static_cast<size_t>(k)];
            if (c <= r) {
                b.add(r, c, values[static_cast<size_t>(k)]);
            }
        }
    }
    return b.finalize(ensure_explicit_diagonal);
}

std::vector<Complex> ComplexCsrMatrix::to_dense_row_major() const {
    std::vector<Complex> dense(static_cast<size_t>(n_rows) * static_cast<size_t>(n_cols), {0.0, 0.0});
    for (int r = 0; r < n_rows; ++r) {
        for (int k = row_offsets[static_cast<size_t>(r)];
             k < row_offsets[static_cast<size_t>(r + 1)]; ++k) {
            dense[static_cast<size_t>(r) * static_cast<size_t>(n_cols) +
                  static_cast<size_t>(col_indices[static_cast<size_t>(k)])] =
                values[static_cast<size_t>(k)];
        }
    }
    return dense;
}

void ComplexCsrMatrix::append_real_split_triplets(
    int row_block_offset,
    int col_block_offset,
    int full_complex_dim,
    Complex scale,
    std::vector<int> &rows_0based,
    std::vector<int> &cols_0based,
    std::vector<double> &vals) const
{
    for (int r = 0; r < n_rows; ++r) {
        const int gr = row_block_offset + r;
        for (int k = row_offsets[static_cast<size_t>(r)];
             k < row_offsets[static_cast<size_t>(r + 1)]; ++k) {
            const int gc = col_block_offset + col_indices[static_cast<size_t>(k)];
            const Complex v = scale * values[static_cast<size_t>(k)];
            const double vr = v.real();
            const double vi = v.imag();
            if (vr != 0.0) {
                rows_0based.push_back(gr);
                cols_0based.push_back(gc);
                vals.push_back(vr);
                rows_0based.push_back(full_complex_dim + gr);
                cols_0based.push_back(full_complex_dim + gc);
                vals.push_back(vr);
            }
            if (vi != 0.0) {
                rows_0based.push_back(gr);
                cols_0based.push_back(full_complex_dim + gc);
                vals.push_back(-vi);
                rows_0based.push_back(full_complex_dim + gr);
                cols_0based.push_back(gc);
                vals.push_back(+vi);
            }
        }
    }
}

ComplexCsrMatrix ComplexCsrBuilder::finalize(bool keep_explicit_diagonal, double drop_tol) {
    ComplexCsrMatrix mat;
    mat.n_rows = n_rows_;
    mat.n_cols = n_cols_;
    mat.row_offsets.assign(static_cast<size_t>(n_rows_ + 1), 0);

    if (keep_explicit_diagonal) {
        const int diag_n = std::min(n_rows_, n_cols_);
        for (int i = 0; i < diag_n; ++i) {
            entries_.push_back({i, i, Complex{0.0, 0.0}});
        }
    }

    std::sort(entries_.begin(), entries_.end(), [](const Entry &a, const Entry &b) {
        return (a.row != b.row) ? (a.row < b.row) : (a.col < b.col);
    });

    mat.col_indices.reserve(entries_.size());
    mat.values.reserve(entries_.size());

    size_t i = 0;
    while (i < entries_.size()) {
        const int r = entries_[i].row;
        const int c = entries_[i].col;
        Complex sum = entries_[i].val;
        ++i;
        while (i < entries_.size() && entries_[i].row == r && entries_[i].col == c) {
            sum += entries_[i].val;
            ++i;
        }
        const bool is_diag = (r == c);
        if ((keep_explicit_diagonal && is_diag) || std::abs(sum) > drop_tol) {
            mat.col_indices.push_back(c);
            mat.values.push_back(sum);
            ++mat.row_offsets[static_cast<size_t>(r + 1)];
        }
    }

    for (int r = 0; r < n_rows_; ++r) {
        mat.row_offsets[static_cast<size_t>(r + 1)] += mat.row_offsets[static_cast<size_t>(r)];
    }
    return mat;
}

// ============================================================================
// Tangent Frames & Exact Disjoint Magnetoelastic Derivatives
// ============================================================================

namespace {

bool build_tangent_frames_masked(
    const double *m0_soa,
    uint32_t n_nodes,
    const std::vector<uint8_t> *active_fm_mask,
    std::vector<NodalTangentFrame> &out_frames,
    std::string &error)
{
    error.clear();
    if (m0_soa == nullptr || n_nodes == 0u) {
        error = "build_tangent_frames: null or empty m0_soa";
        return false;
    }
    out_frames.resize(n_nodes);
    for (uint32_t i = 0; i < n_nodes; ++i) {
        const bool is_active_fm = (active_fm_mask == nullptr) ||
                                  (i < active_fm_mask->size() && (*active_fm_mask)[i] != 0u);
        const Vec3 m_raw{
            m0_soa[i],
            m0_soa[n_nodes + i],
            m0_soa[2u * n_nodes + i],
        };
        const double n = norm3(m_raw);
        if (!is_active_fm && (!std::isfinite(n) || n < 1.0e-12)) {
            // Non-magnetic air/passive elastic vertex has no magnetic DOFs; assign benign identity frame.
            out_frames[i] = {{0.0, 0.0, 1.0}, {1.0, 0.0, 0.0}, {0.0, 1.0, 0.0}};
            continue;
        }
        if (!std::isfinite(n) || n < 1.0e-12) {
            error = "build_tangent_frames: non-finite or zero m0 at ferromagnetic node " + std::to_string(i);
            return false;
        }
        const Vec3 m0{m_raw[0] / n, m_raw[1] / n, m_raw[2] / n};
        Vec3 e1{};
        if (std::abs(m0[2]) > 0.9) {
            const Vec3 ref{1.0, 0.0, 0.0};
            const double proj = dot3(ref, m0);
            e1 = normalize3({ref[0] - proj * m0[0], ref[1] - proj * m0[1], ref[2] - proj * m0[2]});
        } else {
            e1 = normalize3(cross3({0.0, 0.0, 1.0}, m0));
        }
        const Vec3 e2 = normalize3(cross3(m0, e1));
        out_frames[i] = {m0, e1, e2};
    }
    return true;
}

// Differentiate the local constitutive polynomial exactly with a symmetric stencil.
// Four nodes suffice through degree four; the highest cubic invariant has degree eight.
template <class Accumulate>
void differentiate_material_polynomial(const ElasticRegionMaterial &material, const Vec3 &m,
                                      int axis, Accumulate accumulate) {
    const bool high = material.include_lattice_rotation && (material.kc2_j_m3 != 0.0 || material.kc3_j_m3 != 0.0);
    const std::array<double, 4> weights = high
        ? std::array<double, 4>{4.0/5.0, -1.0/5.0, 4.0/105.0, -1.0/280.0}
        : std::array<double, 4>{2.0/3.0, -1.0/12.0, 0.0, 0.0};
    constexpr double h = 0.25;
    for (int j = 0; j < (high ? 4 : 2); ++j) {
        Vec3 plus = m, minus = m;
        plus[axis] += (j + 1) * h;
        minus[axis] -= (j + 1) * h;
        accumulate(plus, minus, weights[j]/h);
    }
}

} // namespace

bool build_tangent_frames(
    const double *m0_soa,
    uint32_t n_nodes,
    std::vector<NodalTangentFrame> &out_frames,
    std::string &error)
{
    return build_tangent_frames_masked(m0_soa, n_nodes, nullptr, out_frames, error);
}

std::array<Mat3, 3> evaluate_d_sigma_mag_dm(
    const ElasticRegionMaterial &mat,
    const Vec3 &m0,
    const Vec3 &theta0)
{
    std::array<Mat3, 3> out{};
    if (!mat.is_ferromagnet) {
        return out;
    }

    auto eval_total_sigma = [&](const Vec3 &m) -> Mat3 {
        Mat3 s{};
        if (mat.mel_kind != MagnetostrictionKind::None) {
            const Vec6 s_voigt = evaluate_symmetric_mel_stress_lab(mat, m);
            s = unpack_voigt_symmetric(s_voigt);
        }
        if (mat.include_lattice_rotation) {
            const MelcherRotationalPointEval rot = evaluate_melcher_rotational_coupling(mat, m, theta0);
            for (int a = 0; a < 3; ++a) {
                for (int b = 0; b < 3; ++b) {
                    s[a][b] += rot.sigma_rot[a][b];
                }
            }
        }
        return s;
    };

    for (int r = 0; r < 3; ++r) {
        differentiate_material_polynomial(mat, m0, r, [&](const Vec3 &p, const Vec3 &n, double weight) {
            const Mat3 plus = eval_total_sigma(p), minus = eval_total_sigma(n);
            for (int i = 0; i < 3; ++i) for (int j = 0; j < 3; ++j) {
                out[r][i][j] += weight * (plus[i][j] - minus[i][j]);
            }
        });
    }
    return out;
}

Mat3 evaluate_d2_e_mel_dm2(
    const ElasticRegionMaterial &mat,
    const Vec3 &m0,
    const Vec6 &eps0_voigt_lab,
    const Vec3 &theta0)
{
    Mat3 hess{};
    if (!mat.is_ferromagnet) {
        return hess;
    }

    auto eval_grad_e_mel = [&](const Vec3 &m) -> Vec3 {
        Vec3 grad{0.0, 0.0, 0.0};
        if (mat.mel_kind != MagnetostrictionKind::None) {
            double e_tmp = 0.0;
            Vec3 neg_g{0.0, 0.0, 0.0};
            evaluate_symmetric_mel_energy_and_neg_dm(mat, m, eps0_voigt_lab, e_tmp, neg_g);
            grad[0] -= neg_g[0];
            grad[1] -= neg_g[1];
            grad[2] -= neg_g[2];
        }
        if (mat.include_lattice_rotation) {
            const MelcherRotationalPointEval rot = evaluate_melcher_rotational_coupling(mat, m, theta0);
            grad[0] -= rot.neg_de_rot_dm[0];
            grad[1] -= rot.neg_de_rot_dm[1];
            grad[2] -= rot.neg_de_rot_dm[2];
        }
        return grad;
    };

    for (int c = 0; c < 3; ++c) {
        differentiate_material_polynomial(mat, m0, c, [&](const Vec3 &p, const Vec3 &n, double weight) {
            const Vec3 plus = eval_grad_e_mel(p), minus = eval_grad_e_mel(n);
            for (int r = 0; r < 3; ++r) hess[r][c] += weight * (plus[r] - minus[r]);
        });
    }
    if (mat.include_shape_rotation && mat.ms_a_m > 0.0) {
        const Mat3 h_shape = evaluate_d2_e_shape_dm2(mat, reconstruct_disp_grad_lab(eps0_voigt_lab, theta0));
        for (int r = 0; r < 3; ++r) {
            for (int c = 0; c < 3; ++c) {
                hess[r][c] += h_shape[r][c];
            }
        }
    }
    for (int a = 0; a < 3; ++a) {
        for (int b = a + 1; b < 3; ++b) {
            const double sym = 0.5 * (hess[a][b] + hess[b][a]);
            hess[a][b] = hess[b][a] = sym;
        }
    }
    return hess;
}

void evaluate_magnetic_anisotropy_field_and_hessian(
    const ElasticRegionMaterial &mat,
    const Vec3 &m0,
    Vec3 &out_neg_de_ani_dm,
    Mat3 &out_hess_ani)
{
    evaluate_anisotropy_derivatives(mat, m0, out_neg_de_ani_dm, out_hess_ani);
    for (double &component : out_neg_de_ani_dm) component = -component;
}

// ============================================================================
// CoupledMagnonPolaronPencil: Mandatory Congruent Scaling & Block Builders
// ============================================================================

void CoupledMagnonPolaronPencil::build_congruent_scaling(double omega_ref_rad_s) {
    const int n_pd = (n_phi_demag > 0 || n_phi_e > 0) ? n_phi_demag : n_phi;
    const int n_pe = n_phi_e;
    if (n_phi != n_pd + n_pe) {
        n_phi = n_pd + n_pe;
    }

    const double norm_aqq = A_qq.frobenius_norm();
    const double norm_gqq = G_qq.frobenius_norm();
    const double norm_kuu = K_uu.frobenius_norm();
    const double norm_muu = M_uu.frobenius_norm();
    const double norm_pphi = P_phi.frobenius_norm();
    const double norm_kphie = K_phi_e.frobenius_norm();

    double w_ref = (std::isfinite(omega_ref_rad_s) && omega_ref_rad_s > 0.0)
        ? omega_ref_rad_s
        : 0.0;
    if (!(w_ref > 0.0)) {
        // Estimate physical characteristic angular frequency from operator norms so
        // MHz acoustic resonators and GHz/THz spin-wave pencils stay O(1) conditioned.
        double w_mag = (norm_aqq > 0.0 && norm_gqq > 0.0) ? (norm_aqq / norm_gqq) : 0.0;
        double w_mech = (norm_kuu > 0.0 && norm_muu > 0.0) ? std::sqrt(norm_kuu / norm_muu) : 0.0;
        if (w_mag > 0.0 && w_mech > 0.0) {
            w_ref = std::sqrt(w_mag * w_mech);
        } else if (w_mag > 0.0) {
            w_ref = w_mag;
        } else if (w_mech > 0.0) {
            w_ref = w_mech;
        } else {
            w_ref = kTwoPi * 5.0e9;
        }
        w_ref = std::clamp(w_ref, kTwoPi * 1.0e5, kTwoPi * 1.0e13);
    }

    // Physical reference scales (02 §6.3 L1340):
    //   u_ref = sqrt(mu0 * Ms_ref / (gamma0 * rho_ref * omega_ref))
    //   v_ref = omega_ref * u_ref
    //   E_scale = mu0 * Ms_ref * omega_ref * V_ref / gamma0
    const double ms_use = (ms_ref_a_m > 0.0) ? ms_ref_a_m : 140.0e3;
    const double rho_use = (rho_ref_kg_m3 > 0.0) ? rho_ref_kg_m3 : 5170.0;
    const double gamma_use = (gamma0_m_a_s > 0.0) ? gamma0_m_a_s : 2.211e5;

    double u_ref = (n_q == 0 && n_pd == 0)
        ? 1.0
        : std::sqrt((kMu0 * ms_use) / (gamma_use * rho_use * w_ref));
    // If purely mechanical or extreme aspect ratio, safeguard u_ref with Frobenius balance
    if (norm_aqq > 0.0 && (norm_kuu + w_ref * w_ref * norm_muu) > 0.0) {
        const double u_frob = std::sqrt(norm_aqq / (norm_kuu + w_ref * w_ref * norm_muu));
        if (std::isfinite(u_frob) && u_frob > 0.0) {
            // Keep physical scale when within 3 orders of Frobenius balance; else blend cleanly
            const double ratio = u_ref / u_frob;
            if (ratio < 1.0e-3 || ratio > 1.0e3) {
                u_ref = u_frob;
            }
        }
    }
    const double v_ref = w_ref * u_ref;

    // Characteristic modal energy scale E_scale [J]
    const int n_fm_nodes = std::max(1, n_q / 2);
    const double v_nodal = (fm_volume_m3 > 0.0) ? (fm_volume_m3 / static_cast<double>(n_fm_nodes)) : 1.0e-24;
    double e_scale = (kMu0 * ms_use * w_ref * v_nodal) / gamma_use;
    if (norm_aqq > 0.0 && n_q > 0) {
        const double rms_aqq = norm_aqq / std::sqrt(static_cast<double>(n_q));
        if (std::isfinite(rms_aqq) && rms_aqq > 0.0) {
            e_scale = rms_aqq;
        }
    } else if (norm_muu > 0.0 && n_u > 0) {
        e_scale = (w_ref * w_ref * u_ref * u_ref * norm_muu) / std::sqrt(static_cast<double>(n_u));
    }
    if (!std::isfinite(e_scale) || e_scale <= 0.0) {
        e_scale = 1.0;
    }

    // Scalar magnetostatic potential reference scale phi_ref [A]:
    // Balances |E_scale^{-1} * mu0 * phi_ref^2 * P_phi| ~ O(1)
    double phi_ref = 1.0;
    if (n_pd > 0 && norm_pphi > 0.0) {
        const double rms_p = norm_pphi / std::sqrt(static_cast<double>(n_pd));
        phi_ref = std::sqrt(e_scale / (kMu0 * std::max(rms_p, 1.0e-30)));
    } else if (fm_volume_m3 > 0.0) {
        phi_ref = ms_use * std::cbrt(fm_volume_m3);
    }

    // Pressure reference scale p_ref [Pa]:
    // Balances |E_scale^{-1} * p_ref * u_ref * B_pu| ~ O(1) so saddle-point blocks stay O(1) as nu -> 0.5!
    double p_ref = 1.0;
    if (n_p > 0) {
        const double norm_bpu = B_pu.frobenius_norm();
        const double norm_cpp = C_pp.frobenius_norm();
        const double rms_b = (norm_bpu > 0.0) ? (norm_bpu / std::sqrt(static_cast<double>(n_p))) : 0.0;
        if (rms_b > 0.0 && u_ref > 0.0) {
            p_ref = e_scale / (u_ref * rms_b);
        } else if (norm_cpp > 0.0) {
            const double rms_c = norm_cpp / std::sqrt(static_cast<double>(n_p));
            p_ref = std::sqrt(e_scale / std::max(rms_c, 1.0e-30));
        }
        if (!std::isfinite(p_ref) || !(p_ref > 0.0)) {
            p_ref = 1.0;
        }
    }

    // Scalar piezoelectric potential reference scale phi_e_ref [V]:
    // Balances |E_scale^{-1} * phi_e_ref^2 * K_phi_e| ~ O(1)
    double phi_e_ref = 1.0;
    if (n_pe > 0 && norm_kphie > 0.0) {
        const double rms_ke = norm_kphie / std::sqrt(static_cast<double>(n_pe));
        phi_e_ref = std::sqrt(e_scale / std::max(rms_ke, 1.0e-30));
    }

    scales.omega_ref_rad_s = w_ref;
    scales.u_ref_m = u_ref;
    scales.v_ref_m_s = v_ref;
    scales.phi_ref_a = phi_ref;
    scales.p_ref_pa = p_ref;
    scales.phi_e_ref_v = phi_e_ref;
    scales.e_scale_j = e_scale;

    const double inv_e = 1.0 / e_scale;

    // Build congruently scaled dimensionless blocks:
    //   S   = diag(I_q, phi_ref * I_pd, phi_e_ref * I_pe, u_ref * I_u, v_ref * I_v)
    //   S_L = diag(I_q, -mu0 * phi_ref * I_pd, +phi_e_ref * I_pe, u_ref * I_u, v_ref * I_v)
    //   L_tilde = E_scale^{-1} * S_L^T * L * S
    //   B_tilde = omega_ref * E_scale^{-1} * S_L^T * B * S
    A_qq_s = scale_csr(A_qq, {inv_e, 0.0});
    {
        // B_qq_alpha = -G_qq - D_qq; B_qq_s = omega_ref * E_scale^{-1} * (-G_qq - D_qq)
        ComplexCsrBuilder b(n_q, n_q);
        b.reserve(static_cast<size_t>(G_qq.nnz() + D_qq.nnz()));
        const double fac = -w_ref * inv_e;
        for (int r = 0; r < n_q; ++r) {
            for (int k = G_qq.row_offsets[static_cast<size_t>(r)];
                 k < G_qq.row_offsets[static_cast<size_t>(r + 1)]; ++k) {
                b.add(r, G_qq.col_indices[static_cast<size_t>(k)], fac * G_qq.values[static_cast<size_t>(k)]);
            }
            for (int k = D_qq.row_offsets[static_cast<size_t>(r)];
                 k < D_qq.row_offsets[static_cast<size_t>(r + 1)]; ++k) {
                b.add(r, D_qq.col_indices[static_cast<size_t>(k)], fac * D_qq.values[static_cast<size_t>(k)]);
            }
        }
        B_qq_s = b.finalize(false);
    }

    if (n_phi > 0) {
        // Unified algebraic block phi = [phi_demag (n_pd), phi_e (n_pe)]
        {
            ComplexCsrBuilder bq(n_q, n_phi);
            const Complex sc{inv_e * phi_ref, 0.0};
            for (int r = 0; r < A_qphi.n_rows; ++r) {
                for (int k = A_qphi.row_offsets[static_cast<size_t>(r)];
                     k < A_qphi.row_offsets[static_cast<size_t>(r + 1)]; ++k) {
                    bq.add(r, A_qphi.col_indices[static_cast<size_t>(k)], sc * A_qphi.values[static_cast<size_t>(k)]);
                }
            }
            A_qphi_s = bq.finalize(false);
        }
        {
            ComplexCsrBuilder bpq(n_phi, n_q);
            const Complex sc{-kMu0 * inv_e * phi_ref, 0.0};
            for (int r = 0; r < A_phiq.n_rows; ++r) {
                for (int k = A_phiq.row_offsets[static_cast<size_t>(r)];
                     k < A_phiq.row_offsets[static_cast<size_t>(r + 1)]; ++k) {
                    bpq.add(r, A_phiq.col_indices[static_cast<size_t>(k)], sc * A_phiq.values[static_cast<size_t>(k)]);
                }
            }
            A_phiq_s = bpq.finalize(false);
        }
        {
            ComplexCsrBuilder bpp(n_phi, n_phi);
            bpp.reserve(static_cast<size_t>(P_phi.nnz() + K_phi_e.nnz()));
            const Complex sc_d{-kMu0 * inv_e * phi_ref * phi_ref, 0.0};
            for (int r = 0; r < P_phi.n_rows; ++r) {
                for (int k = P_phi.row_offsets[static_cast<size_t>(r)];
                     k < P_phi.row_offsets[static_cast<size_t>(r + 1)]; ++k) {
                    bpp.add(r, P_phi.col_indices[static_cast<size_t>(k)], sc_d * P_phi.values[static_cast<size_t>(k)]);
                }
            }
            const Complex sc_e{-inv_e * phi_e_ref * phi_e_ref, 0.0};
            for (int r = 0; r < K_phi_e.n_rows; ++r) {
                for (int k = K_phi_e.row_offsets[static_cast<size_t>(r)];
                     k < K_phi_e.row_offsets[static_cast<size_t>(r + 1)]; ++k) {
                    bpp.add(n_pd + r, n_pd + K_phi_e.col_indices[static_cast<size_t>(k)],
                            sc_e * K_phi_e.values[static_cast<size_t>(k)]);
                }
            }
            P_phi_s = bpp.finalize(true);
        }
        {
            ComplexCsrBuilder bup(n_u, n_phi);
            const Complex sc_u{inv_e * u_ref * phi_e_ref, 0.0};
            for (int r = 0; r < A_uphi.n_rows; ++r) {
                for (int k = A_uphi.row_offsets[static_cast<size_t>(r)];
                     k < A_uphi.row_offsets[static_cast<size_t>(r + 1)]; ++k) {
                    bup.add(r, n_pd + A_uphi.col_indices[static_cast<size_t>(k)],
                            sc_u * A_uphi.values[static_cast<size_t>(k)]);
                }
            }
            A_uphi_s = bup.finalize(false);
        }
        {
            ComplexCsrBuilder bpu(n_phi, n_u);
            const Complex sc_u{inv_e * u_ref * phi_e_ref, 0.0};
            for (int r = 0; r < A_phiu.n_rows; ++r) {
                for (int k = A_phiu.row_offsets[static_cast<size_t>(r)];
                     k < A_phiu.row_offsets[static_cast<size_t>(r + 1)]; ++k) {
                    bpu.add(n_pd + r, A_phiu.col_indices[static_cast<size_t>(k)],
                            sc_u * A_phiu.values[static_cast<size_t>(k)]);
                }
            }
            A_phiu_s = bpu.finalize(false);
        }
    } else {
        A_qphi_s = ComplexCsrMatrix{};
        A_phiq_s = ComplexCsrMatrix{};
        P_phi_s = ComplexCsrMatrix{};
        A_uphi_s = ComplexCsrMatrix{};
        A_phiu_s = ComplexCsrMatrix{};
    }

    if (n_p > 0) {
        B_pu_s = scale_csr(B_pu, {inv_e * p_ref * u_ref, 0.0});
        B_up_s = scale_csr(B_up, {inv_e * p_ref * u_ref, 0.0});
        C_pp_s = scale_csr(C_pp, {-inv_e * p_ref * p_ref, 0.0});
    } else {
        B_pu_s = ComplexCsrMatrix{};
        B_up_s = ComplexCsrMatrix{};
        C_pp_s = ComplexCsrMatrix{};
    }

    A_qu_s = scale_csr(A_qu, {inv_e * u_ref, 0.0});
    A_uq_s = scale_csr(A_uq, {inv_e * u_ref, 0.0});
    D_qu_barnett_s = scale_csr(D_qu_barnett, {w_ref * inv_e * u_ref, 0.0});
    D_uq_barnett_s = scale_csr(D_uq_barnett, {w_ref * inv_e * u_ref, 0.0});
    K_uu_s = scale_csr(K_uu, {inv_e * u_ref * u_ref, 0.0});
    D_uu_s = scale_csr(D_uu, {w_ref * inv_e * u_ref * u_ref, 0.0});
    M_uu_s = scale_csr(M_uu, {w_ref * w_ref * inv_e * u_ref * u_ref, 0.0});

    // Record raw SI vs congruently scaled block scale ratio diagnostics
    auto block_rms = [](const ComplexCsrMatrix &m) -> double {
        if (m.n_rows <= 0) return 0.0;
        return m.frobenius_norm() / std::sqrt(static_cast<double>(m.n_rows));
    };
    const double raw_k = block_rms(K_uu);
    const double raw_m = block_rms(M_uu);
    const double raw_a = block_rms(A_qq);
    double raw_max = std::max({raw_k, raw_m, raw_a});
    double raw_min = std::numeric_limits<double>::infinity();
    for (double v : {raw_k, raw_m, raw_a}) {
        if (v > 0.0) raw_min = std::min(raw_min, v);
    }
    scales.raw_si_scale_ratio = (raw_min > 0.0 && std::isfinite(raw_min)) ? (raw_max / raw_min) : 1.0;

    const double sc_k = block_rms(K_uu_s);
    const double sc_m = block_rms(M_uu_s);
    const double sc_a = block_rms(A_qq_s);
    double sc_max = std::max({sc_k, sc_m, sc_a});
    double sc_min = std::numeric_limits<double>::infinity();
    for (double v : {sc_k, sc_m, sc_a}) {
        if (v > 0.0) sc_min = std::min(sc_min, v);
    }
    scales.scaled_scale_ratio = (sc_min > 0.0 && std::isfinite(sc_min)) ? (sc_max / sc_min) : 1.0;
}

ComplexCsrMatrix CoupledMagnonPolaronPencil::build_scaled_impedance_3block(Complex sigma_tilde) const {
    const int n_tot = n_aug();
    const int off_phi = n_q;
    const int off_p = n_q + n_phi;
    const int off_u = n_q + n_phi + n_p;

    ComplexCsrBuilder b(n_tot, n_tot);
    b.reserve(static_cast<size_t>(
        A_qq_s.nnz() + B_qq_s.nnz() + D_qu_barnett_s.nnz() + D_uq_barnett_s.nnz() +
        A_qphi_s.nnz() + A_phiq_s.nnz() + P_phi_s.nnz() + A_uphi_s.nnz() + A_phiu_s.nnz() +
        B_pu_s.nnz() + B_up_s.nnz() + C_pp_s.nnz() +
        A_qu_s.nnz() + A_uq_s.nnz() +
        K_uu_s.nnz() + D_uu_s.nnz() + M_uu_s.nnz()));

    auto add_block = [&](const ComplexCsrMatrix &m, int r_off, int c_off, Complex fac) {
        if (m.empty() || (fac.real() == 0.0 && fac.imag() == 0.0)) return;
        for (int r = 0; r < m.n_rows; ++r) {
            for (int k = m.row_offsets[static_cast<size_t>(r)];
                 k < m.row_offsets[static_cast<size_t>(r + 1)]; ++k) {
                b.add(r_off + r, c_off + m.col_indices[static_cast<size_t>(k)],
                      fac * m.values[static_cast<size_t>(k)]);
            }
        }
    };

    // Row 1 (q): (A_qq_s - sigma_tilde * B_qq_s) q + A_qphi_s phi + (A_qu_s + sigma_tilde * D_qu_barnett_s) u
    add_block(A_qq_s, 0, 0, {1.0, 0.0});
    add_block(B_qq_s, 0, 0, -sigma_tilde);
    add_block(A_qphi_s, 0, off_phi, {1.0, 0.0});
    add_block(A_qu_s, 0, off_u, {1.0, 0.0});
    add_block(D_qu_barnett_s, 0, off_u, sigma_tilde);

    // Row 2a (phi = [phi_demag, phi_e]): A_phiq_s q + P_phi_s phi + A_phiu_s u
    add_block(A_phiq_s, off_phi, 0, {1.0, 0.0});
    add_block(P_phi_s, off_phi, off_phi, {1.0, 0.0});
    add_block(A_phiu_s, off_phi, off_u, {1.0, 0.0});

    // Row 2b (p): C_pp_s p + B_pu_s u  (where C_pp_s = -p_ref^2/E_scale * C_pp < 0)
    add_block(C_pp_s, off_p, off_p, {1.0, 0.0});
    add_block(B_pu_s, off_p, off_u, {1.0, 0.0});

    // Row 3 (u): (A_uq_s + sigma_tilde * D_uq_barnett_s) q + A_uphi_s phi + B_up_s p + (K_uu_s + sigma_tilde * D_uu_s + sigma_tilde^2 * M_uu_s) u
    add_block(A_uq_s, off_u, 0, {1.0, 0.0});
    add_block(D_uq_barnett_s, off_u, 0, sigma_tilde);
    add_block(A_uphi_s, off_u, off_phi, {1.0, 0.0});
    add_block(B_up_s, off_u, off_p, {1.0, 0.0});
    add_block(K_uu_s, off_u, off_u, {1.0, 0.0});
    add_block(D_uu_s, off_u, off_u, sigma_tilde);
    add_block(M_uu_s, off_u, off_u, sigma_tilde * sigma_tilde);

    return b.finalize(true);
}

void CoupledMagnonPolaronPencil::build_scaled_4block_L_and_iB(
    ComplexCsrMatrix &out_L_tilde,
    ComplexCsrMatrix &out_iB_tilde) const
{
    const int n_tot = n_full();
    const int off_phi = n_q;
    const int off_p = n_q + n_phi;
    const int off_u = n_q + n_phi + n_p;
    const int off_v = n_q + n_phi + n_p + n_u;

    ComplexCsrBuilder bL(n_tot, n_tot);
    ComplexCsrBuilder biB(n_tot, n_tot);

    auto add_block = [](ComplexCsrBuilder &dst, const ComplexCsrMatrix &m, int r_off, int c_off, Complex fac) {
        if (m.empty() || (fac.real() == 0.0 && fac.imag() == 0.0)) return;
        for (int r = 0; r < m.n_rows; ++r) {
            for (int k = m.row_offsets[static_cast<size_t>(r)];
                 k < m.row_offsets[static_cast<size_t>(r + 1)]; ++k) {
                dst.add(r_off + r, c_off + m.col_indices[static_cast<size_t>(k)],
                        fac * m.values[static_cast<size_t>(k)]);
            }
        }
    };

    // L_tilde (strictly Hermitian, row-4 L_44 = +M_uu_s):
    //   [ A_qq_s    A_qphi_s   0        A_qu_s    0      ]
    //   [ A_phiq_s  P_phi_s    0        0         0      ]
    //   [ 0         0          C_pp_s   B_pu_s    0      ]
    //   [ A_uq_s    0          B_up_s   K_uu_s    0      ]
    //   [ 0         0          0        0        +M_uu_s ]
    add_block(bL, A_qq_s, 0, 0, {1.0, 0.0});
    add_block(bL, A_qphi_s, 0, off_phi, {1.0, 0.0});
    add_block(bL, A_qu_s, 0, off_u, {1.0, 0.0});
    add_block(bL, A_phiq_s, off_phi, 0, {1.0, 0.0});
    add_block(bL, P_phi_s, off_phi, off_phi, {1.0, 0.0});
    add_block(bL, A_phiu_s, off_phi, off_u, {1.0, 0.0});
    add_block(bL, C_pp_s, off_p, off_p, {1.0, 0.0});
    add_block(bL, B_pu_s, off_p, off_u, {1.0, 0.0});
    add_block(bL, A_uq_s, off_u, 0, {1.0, 0.0});
    add_block(bL, A_uphi_s, off_u, off_phi, {1.0, 0.0});
    add_block(bL, B_up_s, off_u, off_p, {1.0, 0.0});
    add_block(bL, K_uu_s, off_u, off_u, {1.0, 0.0});
    add_block(bL, M_uu_s, off_v, off_v, {1.0, 0.0});

    // i * B_tilde (strictly Hermitian when lossless, algebraic rows phi & p identically zero!):
    //   [  i * B_qq_s            0  0  -i * D_qu_barnett_s   0           ]
    //   [  0                     0  0   0                    0           ]
    //   [  0                     0  0   0                    0           ]
    //   [ -i * D_uq_barnett_s    0  0  -i * D_uu_s          -i * M_uu_s  ]
    //   [  0                     0  0  +i * M_uu_s           0           ]
    add_block(biB, B_qq_s, 0, 0, {0.0, 1.0});
    add_block(biB, D_qu_barnett_s, 0, off_u, {0.0, -1.0});
    add_block(biB, D_uq_barnett_s, off_u, 0, {0.0, -1.0});
    add_block(biB, D_uu_s, off_u, off_u, {0.0, -1.0});
    add_block(biB, M_uu_s, off_u, off_v, {0.0, -1.0});
    add_block(biB, M_uu_s, off_v, off_u, {0.0, +1.0});

    out_L_tilde = bL.finalize(true);
    out_iB_tilde = biB.finalize(false);
}

ComplexCsrMatrix CoupledMagnonPolaronPencil::build_scaled_static_hessian_3block() const {
    return build_scaled_impedance_3block({0.0, 0.0});
}

// ============================================================================
// Post-Unscaling Certification, Chi_ph, Residuals, Driven Power & M_track
// ============================================================================

UnscaledModeCertification unscale_and_certify_mode(
    const CoupledMagnonPolaronPencil &pencil,
    Complex omega_rad_s,
    const std::vector<Complex> &q_tilde,
    const std::vector<Complex> &phi_tilde,
    const std::vector<Complex> &u_tilde,
    const std::vector<Complex> *v_tilde_opt,
    const std::vector<Complex> *p_tilde_opt)
{
    UnscaledModeCertification cert{};
    cert.omega_rad_s = omega_rad_s;
    cert.frequency_hz = omega_rad_s.real() / kTwoPi;
    cert.gamma_rad_s = omega_rad_s.imag();

    const Complex lambda = Complex{0.0, 1.0} * omega_rad_s;

    // 1. STRICT UNSCALING Psi = S * Psi_tilde to physical SI units FIRST!
    cert.q.resize(static_cast<size_t>(pencil.n_q), {0.0, 0.0});
    for (int i = 0; i < pencil.n_q && i < static_cast<int>(q_tilde.size()); ++i) {
        cert.q[static_cast<size_t>(i)] = q_tilde[static_cast<size_t>(i)];
    }
    const int n_pd = (pencil.n_phi_demag > 0 || pencil.n_phi_e > 0) ? pencil.n_phi_demag : pencil.n_phi;
    const int n_pe = pencil.n_phi_e;
    cert.phi.resize(static_cast<size_t>(pencil.n_phi), {0.0, 0.0});
    for (int i = 0; i < pencil.n_phi && i < static_cast<int>(phi_tilde.size()); ++i) {
        const double scale = (i < n_pd) ? pencil.scales.phi_ref_a : pencil.scales.phi_e_ref_v;
        cert.phi[static_cast<size_t>(i)] = scale * phi_tilde[static_cast<size_t>(i)];
    }
    std::vector<Complex> phi_demag(cert.phi.begin(), cert.phi.begin() + std::min<int>(n_pd, pencil.n_phi));
    std::vector<Complex> phi_e;
    if (n_pe > 0 && n_pd + n_pe <= pencil.n_phi) {
        phi_e.assign(cert.phi.begin() + n_pd, cert.phi.begin() + n_pd + n_pe);
    }
    cert.p.resize(static_cast<size_t>(pencil.n_p), {0.0, 0.0});
    if (p_tilde_opt != nullptr) {
        for (int i = 0; i < pencil.n_p && i < static_cast<int>(p_tilde_opt->size()); ++i) {
            cert.p[static_cast<size_t>(i)] = pencil.scales.p_ref_pa * (*p_tilde_opt)[static_cast<size_t>(i)];
        }
    }
    cert.u.resize(static_cast<size_t>(pencil.n_u), {0.0, 0.0});
    for (int i = 0; i < pencil.n_u && i < static_cast<int>(u_tilde.size()); ++i) {
        cert.u[static_cast<size_t>(i)] = pencil.scales.u_ref_m * u_tilde[static_cast<size_t>(i)];
    }
    cert.v.resize(static_cast<size_t>(pencil.n_u), {0.0, 0.0});
    if (v_tilde_opt != nullptr && static_cast<int>(v_tilde_opt->size()) == pencil.n_u) {
        for (int i = 0; i < pencil.n_u; ++i) {
            cert.v[static_cast<size_t>(i)] = pencil.scales.v_ref_m_s * (*v_tilde_opt)[static_cast<size_t>(i)];
        }
    } else {
        for (int i = 0; i < pencil.n_u; ++i) {
            cert.v[static_cast<size_t>(i)] = lambda * cert.u[static_cast<size_t>(i)];
        }
    }

    // 2. Physical diagonal sector energies (04 §3.4.5 L720-723) strictly on unscaled SI vectors!
    double e_mag = 0.0;
    if (pencil.n_q > 0) {
        e_mag += 0.25 * pencil.A_qq.quadratic_form(cert.q, cert.q).real();
    }
    if (n_pd > 0) {
        // Positive magnetostatic energy after Schur elimination: +(1/4)*mu0 * phi^H P phi!
        e_mag += 0.25 * kMu0 * pencil.P_phi.quadratic_form(phi_demag, phi_demag).real();
    }
    double e_pot_mech = 0.0;
    double e_kin_mech = 0.0;
    if (pencil.n_u > 0) {
        e_pot_mech = 0.25 * pencil.K_uu.quadratic_form(cert.u, cert.u).real();
        if (pencil.n_p > 0) {
            // Exact Taylor-Hood volumetric elastic energy: +(1/4) * p^H C_pp p
            e_pot_mech += 0.25 * pencil.C_pp.quadratic_form(cert.p, cert.p).real();
        }
        if (n_pe > 0) {
            // Electromechanical stiffened potential energy includes +(1/4) phi_e^H K_phi_e phi_e!
            e_pot_mech += 0.25 * pencil.K_phi_e.quadratic_form(phi_e, phi_e).real();
        }
        // Use v = lambda * u for kinetic energy (exact modal velocity)
        std::vector<Complex> v_modal(static_cast<size_t>(pencil.n_u));
        for (int i = 0; i < pencil.n_u; ++i) {
            v_modal[static_cast<size_t>(i)] = lambda * cert.u[static_cast<size_t>(i)];
        }
        e_kin_mech = 0.25 * pencil.M_uu.quadratic_form(v_modal, v_modal).real();
    }
    cert.e_mag_j = std::max(0.0, e_mag);
    cert.e_pot_mech_j = std::max(0.0, e_pot_mech);
    cert.e_kin_mech_j = std::max(0.0, e_kin_mech);
    const double e_ph = cert.e_pot_mech_j + cert.e_kin_mech_j;
    const double e_denom = cert.e_mag_j + e_ph;
    cert.chi_ph = (e_denom > 0.0) ? std::clamp(e_ph / e_denom, 0.0, 1.0) : 0.0;

    // 3. Original-descriptor unscaled block residuals (04 §3.4.5 L712-715)
    const double p_tilde_norm = (p_tilde_opt != nullptr) ? l2_norm_complex(*p_tilde_opt) : 0.0;
    const double z_tilde_norm = std::hypot(
        std::hypot(l2_norm_complex(q_tilde), l2_norm_complex(phi_tilde)),
        std::hypot(p_tilde_norm, l2_norm_complex(u_tilde)));
    const double row_scale_q = pencil.scales.e_scale_j * z_tilde_norm;
    const double row_scale_phi = (pencil.scales.phi_ref_a > 0.0)
        ? (pencil.scales.e_scale_j / (kMu0 * pencil.scales.phi_ref_a)) * z_tilde_norm
        : 0.0;
    const double row_scale_p = (pencil.scales.p_ref_pa > 0.0)
        ? (pencil.scales.e_scale_j / pencil.scales.p_ref_pa) * z_tilde_norm
        : 0.0;
    const double row_scale_phi_e = (pencil.scales.phi_e_ref_v > 0.0)
        ? (pencil.scales.e_scale_j / pencil.scales.phi_e_ref_v) * z_tilde_norm
        : 0.0;
    const double row_scale_u = (pencil.scales.u_ref_m > 0.0)
        ? (pencil.scales.e_scale_j / pencil.scales.u_ref_m) * z_tilde_norm
        : 0.0;

    if (pencil.n_q > 0) {
        std::vector<Complex> t_aqq, t_aqphi, t_aqu, t_gq, t_dq;
        pencil.A_qq.spmv(cert.q, t_aqq);
        if (n_pd > 0) {
            pencil.A_qphi.spmv(phi_demag, t_aqphi);
        } else {
            t_aqphi.assign(static_cast<size_t>(pencil.n_q), {0.0, 0.0});
        }
        if (pencil.n_u > 0) {
            pencil.A_qu.spmv(cert.u, t_aqu);
        } else {
            t_aqu.assign(static_cast<size_t>(pencil.n_q), {0.0, 0.0});
        }
        pencil.G_qq.spmv(cert.q, t_gq);
        pencil.D_qq.spmv(cert.q, t_dq);
        std::vector<Complex> t_dqu;
        const bool has_dqu = (pencil.n_u > 0 && pencil.D_qu_barnett.nnz() > 0);
        if (has_dqu) {
            pencil.D_qu_barnett.spmv(cert.u, t_dqu);
        }

        std::vector<Complex> bq(static_cast<size_t>(pencil.n_q));
        std::vector<Complex> rq(static_cast<size_t>(pencil.n_q));
        for (int i = 0; i < pencil.n_q; ++i) {
            const size_t idx = static_cast<size_t>(i);
            bq[idx] = -(t_gq[idx] + t_dq[idx]); // B_qq_alpha * q
            rq[idx] = t_aqq[idx] + t_aqphi[idx] + t_aqu[idx] - lambda * bq[idx];
            if (has_dqu) {
                rq[idx] += lambda * t_dqu[idx];
            }
        }
        double active_q =
            l2_norm_complex(t_aqq) + l2_norm_complex(t_aqphi) + l2_norm_complex(t_aqu) +
            std::abs(lambda) * l2_norm_complex(bq);
        if (has_dqu) {
            active_q += std::abs(lambda) * l2_norm_complex(t_dqu);
        }
        cert.eps_q = block_rel_residual(l2_norm_complex(rq), active_q, row_scale_q);
    }

    double eps_phi_demag = 0.0;
    if (n_pd > 0) {
        std::vector<Complex> t_pphi, t_aphiq;
        pencil.P_phi.spmv(phi_demag, t_pphi);
        pencil.A_phiq.spmv(cert.q, t_aphiq);
        std::vector<Complex> rphi(static_cast<size_t>(n_pd));
        for (int i = 0; i < n_pd; ++i) {
            rphi[static_cast<size_t>(i)] =
                t_pphi[static_cast<size_t>(i)] + t_aphiq[static_cast<size_t>(i)];
        }
        const double active_phi = l2_norm_complex(t_pphi) + l2_norm_complex(t_aphiq);
        eps_phi_demag = block_rel_residual(l2_norm_complex(rphi), active_phi, row_scale_phi);
    }
    double eps_phi_e = 0.0;
    if (n_pe > 0) {
        std::vector<Complex> t_kphie, t_aphiu;
        pencil.K_phi_e.spmv(phi_e, t_kphie);
        if (pencil.n_u > 0) {
            pencil.A_phiu.spmv(cert.u, t_aphiu);
        } else {
            t_aphiu.assign(static_cast<size_t>(n_pe), {0.0, 0.0});
        }
        std::vector<Complex> rpe(static_cast<size_t>(n_pe));
        for (int i = 0; i < n_pe; ++i) {
            rpe[static_cast<size_t>(i)] = t_aphiu[static_cast<size_t>(i)] - t_kphie[static_cast<size_t>(i)];
        }
        const double active_pe = l2_norm_complex(t_aphiu) + l2_norm_complex(t_kphie);
        eps_phi_e = block_rel_residual(l2_norm_complex(rpe), active_pe, row_scale_phi_e);
    }
    cert.eps_phi = std::max(eps_phi_demag, eps_phi_e);

    if (pencil.n_p > 0) {
        std::vector<Complex> t_bpu, t_cpp;
        pencil.B_pu.spmv(cert.u, t_bpu);
        pencil.C_pp.spmv(cert.p, t_cpp);
        std::vector<Complex> rp(static_cast<size_t>(pencil.n_p));
        for (int i = 0; i < pencil.n_p; ++i) {
            rp[static_cast<size_t>(i)] = t_bpu[static_cast<size_t>(i)] - t_cpp[static_cast<size_t>(i)];
        }
        // Frequency-independent physical scale ||B_pu||_rms * ||u|| prevents noise/noise blowup
        // on exact divergence-free pure-shear modes (div(u) = 0, p = 0) such as SH1!
        const double p_u_scale = (pencil.n_u > 0 && pencil.scales.u_ref_m > 0.0 && pencil.scales.p_ref_pa > 0.0)
            ? (pencil.scales.e_scale_j / pencil.scales.p_ref_pa) * (l2_norm_complex(cert.u) / pencil.scales.u_ref_m)
            : row_scale_p;
        const double active_p = std::max(l2_norm_complex(t_bpu) + l2_norm_complex(t_cpp), p_u_scale);
        cert.eps_p = block_rel_residual(l2_norm_complex(rp), active_p, row_scale_p);
    }

    if (pencil.n_u > 0) {
        std::vector<Complex> t_auq, t_auphi, t_bup, t_ku, t_du, t_mu;
        if (pencil.n_q > 0) {
            pencil.A_uq.spmv(cert.q, t_auq);
        } else {
            t_auq.assign(static_cast<size_t>(pencil.n_u), {0.0, 0.0});
        }
        if (pencil.n_p > 0) {
            pencil.B_up.spmv(cert.p, t_bup);
        } else {
            t_bup.assign(static_cast<size_t>(pencil.n_u), {0.0, 0.0});
        }
        if (n_pe > 0) {
            pencil.A_uphi.spmv(phi_e, t_auphi);
        } else {
            t_auphi.assign(static_cast<size_t>(pencil.n_u), {0.0, 0.0});
        }
        pencil.K_uu.spmv(cert.u, t_ku);
        pencil.D_uu.spmv(cert.u, t_du);
        pencil.M_uu.spmv(cert.u, t_mu);
        std::vector<Complex> t_duq;
        const bool has_duq = (pencil.n_q > 0 && pencil.D_uq_barnett.nnz() > 0);
        if (has_duq) {
            pencil.D_uq_barnett.spmv(cert.q, t_duq);
        }

        std::vector<Complex> ru(static_cast<size_t>(pencil.n_u));
        const Complex lam2 = lambda * lambda;
        for (int i = 0; i < pencil.n_u; ++i) {
            const size_t idx = static_cast<size_t>(i);
            ru[idx] = t_auq[idx] + t_auphi[idx] + t_bup[idx] + t_ku[idx] + lambda * t_du[idx] + lam2 * t_mu[idx];
            if (has_duq) {
                ru[idx] += lambda * t_duq[idx];
            }
        }
        double active_u =
            l2_norm_complex(t_auq) + l2_norm_complex(t_auphi) + l2_norm_complex(t_bup) + l2_norm_complex(t_ku) +
            std::abs(lambda) * l2_norm_complex(t_du) +
            std::norm(lambda) * l2_norm_complex(t_mu);
        if (has_duq) {
            active_u += std::abs(lambda) * l2_norm_complex(t_duq);
        }
        cert.eps_u = block_rel_residual(l2_norm_complex(ru), active_u, row_scale_u);
    }

    cert.max_block_residual = std::max({cert.eps_q, cert.eps_phi, cert.eps_p, cert.eps_u});
    return cert;
}

UnscaledDrivenResponsePoint unscale_and_certify_driven_point(
    const CoupledMagnonPolaronPencil &pencil,
    double omega_rad_s,
    const std::vector<Complex> &q_tilde,
    const std::vector<Complex> &phi_tilde,
    const std::vector<Complex> &u_tilde,
    const std::vector<Complex> &f_q_drive,
    const std::vector<Complex> &f_u_drive,
    const std::vector<Complex> *f_phi_drive_opt,
    const std::vector<Complex> *p_tilde_opt)
{
    UnscaledDrivenResponsePoint pt{};
    pt.omega_rad_s = omega_rad_s;
    pt.frequency_hz = omega_rad_s / kTwoPi;
    const Complex iw{0.0, omega_rad_s};
    const double w2 = omega_rad_s * omega_rad_s;
    const int n_pd = (pencil.n_phi_demag > 0 || pencil.n_phi_e > 0) ? pencil.n_phi_demag : pencil.n_phi;
    const int n_pe = pencil.n_phi_e;

    pt.q.assign(static_cast<size_t>(pencil.n_q), {0.0, 0.0});
    for (int i = 0; i < pencil.n_q && i < static_cast<int>(q_tilde.size()); ++i) {
        pt.q[static_cast<size_t>(i)] = q_tilde[static_cast<size_t>(i)];
    }
    pt.phi.assign(static_cast<size_t>(pencil.n_phi), {0.0, 0.0});
    for (int i = 0; i < pencil.n_phi && i < static_cast<int>(phi_tilde.size()); ++i) {
        const double sc = (i < n_pd) ? pencil.scales.phi_ref_a : pencil.scales.phi_e_ref_v;
        pt.phi[static_cast<size_t>(i)] = sc * phi_tilde[static_cast<size_t>(i)];
    }
    std::vector<Complex> phi_demag(pt.phi.begin(), pt.phi.begin() + std::min<int>(n_pd, pencil.n_phi));
    std::vector<Complex> phi_e;
    if (n_pe > 0 && n_pd + n_pe <= pencil.n_phi) {
        phi_e.assign(pt.phi.begin() + n_pd, pt.phi.begin() + n_pd + n_pe);
    }
    pt.p.assign(static_cast<size_t>(pencil.n_p), {0.0, 0.0});
    if (p_tilde_opt != nullptr) {
        for (int i = 0; i < pencil.n_p && i < static_cast<int>(p_tilde_opt->size()); ++i) {
            pt.p[static_cast<size_t>(i)] = pencil.scales.p_ref_pa * (*p_tilde_opt)[static_cast<size_t>(i)];
        }
    }
    pt.u.assign(static_cast<size_t>(pencil.n_u), {0.0, 0.0});
    for (int i = 0; i < pencil.n_u && i < static_cast<int>(u_tilde.size()); ++i) {
        pt.u[static_cast<size_t>(i)] = pencil.scales.u_ref_m * u_tilde[static_cast<size_t>(i)];
    }

    // Scatter free mechanical DOFs back to full mechanical vector space
    pt.u_full.resize(pencil.full_u_dof_to_free.size());
    for (size_t full = 0; full < pt.u_full.size(); ++full) {
        pt.u_full[full] = pencil.displacement_envelope_at(pt.u, full);
    }

    const double p_tilde_norm = (p_tilde_opt != nullptr) ? l2_norm_complex(*p_tilde_opt) : 0.0;
    const double x_tilde_norm = std::hypot(
        std::hypot(l2_norm_complex(q_tilde), l2_norm_complex(phi_tilde)),
        std::hypot(p_tilde_norm, l2_norm_complex(u_tilde)));
    const double row_scale_q = pencil.scales.e_scale_j * x_tilde_norm;
    const double row_scale_phi = (pencil.scales.phi_ref_a > 0.0)
        ? (pencil.scales.e_scale_j / (kMu0 * pencil.scales.phi_ref_a)) * x_tilde_norm
        : 0.0;
    const double row_scale_p = (pencil.scales.p_ref_pa > 0.0)
        ? (pencil.scales.e_scale_j / pencil.scales.p_ref_pa) * x_tilde_norm
        : 0.0;
    const double row_scale_phi_e = (pencil.scales.phi_e_ref_v > 0.0)
        ? (pencil.scales.e_scale_j / pencil.scales.phi_e_ref_v) * x_tilde_norm
        : 0.0;
    const double row_scale_u = (pencil.scales.u_ref_m > 0.0)
        ? (pencil.scales.e_scale_j / pencil.scales.u_ref_m) * x_tilde_norm
        : 0.0;

    if (pencil.n_q > 0) {
        std::vector<Complex> t_aqq, t_aqphi, t_aqu, t_gq, t_dq;
        pencil.A_qq.spmv(pt.q, t_aqq);
        if (n_pd > 0) pencil.A_qphi.spmv(phi_demag, t_aqphi);
        else t_aqphi.assign(static_cast<size_t>(pencil.n_q), {0.0, 0.0});
        if (pencil.n_u > 0) pencil.A_qu.spmv(pt.u, t_aqu);
        else t_aqu.assign(static_cast<size_t>(pencil.n_q), {0.0, 0.0});
        pencil.G_qq.spmv(pt.q, t_gq);
        pencil.D_qq.spmv(pt.q, t_dq);
        std::vector<Complex> t_dqu;
        const bool has_dqu = (pencil.n_u > 0 && pencil.D_qu_barnett.nnz() > 0);
        if (has_dqu) {
            pencil.D_qu_barnett.spmv(pt.u, t_dqu);
        }

        std::vector<Complex> rq(static_cast<size_t>(pencil.n_q));
        for (int i = 0; i < pencil.n_q; ++i) {
            const size_t idx = static_cast<size_t>(i);
            const Complex fq = (idx < f_q_drive.size()) ? f_q_drive[idx] : Complex{0.0, 0.0};
            rq[idx] = t_aqq[idx] + iw * (t_gq[idx] + t_dq[idx]) + t_aqphi[idx] + t_aqu[idx] - fq;
            if (has_dqu) {
                rq[idx] += iw * t_dqu[idx];
            }
        }
        double active_q =
            l2_norm_complex(t_aqq) + omega_rad_s * (l2_norm_complex(t_gq) + l2_norm_complex(t_dq)) +
            l2_norm_complex(t_aqphi) + l2_norm_complex(t_aqu) + l2_norm_complex(f_q_drive);
        if (has_dqu) {
            active_q += omega_rad_s * l2_norm_complex(t_dqu);
        }
        pt.eps_q = block_rel_residual(l2_norm_complex(rq), active_q, row_scale_q);
    }

    double eps_phi_demag = 0.0;
    if (n_pd > 0) {
        std::vector<Complex> t_pphi, t_aphiq;
        pencil.P_phi.spmv(phi_demag, t_pphi);
        pencil.A_phiq.spmv(pt.q, t_aphiq);
        std::vector<Complex> rphi(static_cast<size_t>(n_pd));
        for (int i = 0; i < n_pd; ++i) {
            rphi[static_cast<size_t>(i)] = t_pphi[static_cast<size_t>(i)] + t_aphiq[static_cast<size_t>(i)];
        }
        const double active_phi = l2_norm_complex(t_pphi) + l2_norm_complex(t_aphiq);
        eps_phi_demag = block_rel_residual(l2_norm_complex(rphi), active_phi, row_scale_phi);
    }
    double eps_phi_e = 0.0;
    if (n_pe > 0) {
        std::vector<Complex> t_kphie, t_aphiu;
        pencil.K_phi_e.spmv(phi_e, t_kphie);
        if (pencil.n_u > 0) pencil.A_phiu.spmv(pt.u, t_aphiu);
        else t_aphiu.assign(static_cast<size_t>(n_pe), {0.0, 0.0});
        std::vector<Complex> rpe(static_cast<size_t>(n_pe));
        double f_pe_norm2 = 0.0;
        for (int i = 0; i < n_pe; ++i) {
            const size_t gidx = static_cast<size_t>(n_pd + i);
            const Complex fpe = (f_phi_drive_opt != nullptr && gidx < f_phi_drive_opt->size())
                ? (*f_phi_drive_opt)[gidx]
                : Complex{0.0, 0.0};
            f_pe_norm2 += std::norm(fpe);
            rpe[static_cast<size_t>(i)] = t_aphiu[static_cast<size_t>(i)] - t_kphie[static_cast<size_t>(i)] - fpe;
        }
        const double active_pe = l2_norm_complex(t_aphiu) + l2_norm_complex(t_kphie) + std::sqrt(f_pe_norm2);
        eps_phi_e = block_rel_residual(l2_norm_complex(rpe), active_pe, row_scale_phi_e);
    }
    pt.eps_phi = std::max(eps_phi_demag, eps_phi_e);

    if (pencil.n_p > 0) {
        std::vector<Complex> t_bpu, t_cpp;
        pencil.B_pu.spmv(pt.u, t_bpu);
        pencil.C_pp.spmv(pt.p, t_cpp);
        std::vector<Complex> rp(static_cast<size_t>(pencil.n_p));
        for (int i = 0; i < pencil.n_p; ++i) {
            rp[static_cast<size_t>(i)] = t_bpu[static_cast<size_t>(i)] - t_cpp[static_cast<size_t>(i)];
        }
        const double p_u_scale = (pencil.n_u > 0 && pencil.scales.u_ref_m > 0.0 && pencil.scales.p_ref_pa > 0.0)
            ? (pencil.scales.e_scale_j / pencil.scales.p_ref_pa) * (l2_norm_complex(pt.u) / pencil.scales.u_ref_m)
            : row_scale_p;
        const double active_p = std::max(l2_norm_complex(t_bpu) + l2_norm_complex(t_cpp), p_u_scale);
        pt.eps_p = block_rel_residual(l2_norm_complex(rp), active_p, row_scale_p);
    }

    if (pencil.n_u > 0) {
        std::vector<Complex> t_auq, t_auphi, t_bup, t_ku, t_du, t_mu;
        if (pencil.n_q > 0) pencil.A_uq.spmv(pt.q, t_auq);
        else t_auq.assign(static_cast<size_t>(pencil.n_u), {0.0, 0.0});
        if (n_pe > 0) pencil.A_uphi.spmv(phi_e, t_auphi);
        else t_auphi.assign(static_cast<size_t>(pencil.n_u), {0.0, 0.0});
        if (pencil.n_p > 0) pencil.B_up.spmv(pt.p, t_bup);
        else t_bup.assign(static_cast<size_t>(pencil.n_u), {0.0, 0.0});
        pencil.K_uu.spmv(pt.u, t_ku);
        pencil.D_uu.spmv(pt.u, t_du);
        pencil.M_uu.spmv(pt.u, t_mu);
        std::vector<Complex> t_duq;
        const bool has_duq = (pencil.n_q > 0 && pencil.D_uq_barnett.nnz() > 0);
        if (has_duq) {
            pencil.D_uq_barnett.spmv(pt.q, t_duq);
        }

        std::vector<Complex> ru(static_cast<size_t>(pencil.n_u));
        for (int i = 0; i < pencil.n_u; ++i) {
            const size_t idx = static_cast<size_t>(i);
            const Complex fu = (idx < f_u_drive.size()) ? f_u_drive[idx] : Complex{0.0, 0.0};
            ru[idx] = t_auq[idx] + t_auphi[idx] + t_bup[idx] + t_ku[idx] + iw * t_du[idx] - w2 * t_mu[idx] - fu;
            if (has_duq) {
                ru[idx] += iw * t_duq[idx];
            }
        }
        double active_u =
            l2_norm_complex(t_auq) + l2_norm_complex(t_auphi) + l2_norm_complex(t_bup) + l2_norm_complex(t_ku) +
            omega_rad_s * l2_norm_complex(t_du) +
            w2 * l2_norm_complex(t_mu) + l2_norm_complex(f_u_drive);
        if (has_duq) {
            active_u += omega_rad_s * l2_norm_complex(t_duq);
        }
        pt.eps_u = block_rel_residual(l2_norm_complex(ru), active_u, row_scale_u);
    }

    pt.max_block_residual = std::max({pt.eps_q, pt.eps_phi, pt.eps_p, pt.eps_u});

    // Period-averaged absorbed power (02 §6.3 L1381 + electrical IDT input power):
    //   P_abs(omega) = -(omega/2) * Im(f_q^H q + f_phi_e^H phi_e + f_u^H u) >= 0
    Complex work{0.0, 0.0};
    for (int i = 0; i < pencil.n_q && i < static_cast<int>(f_q_drive.size()); ++i) {
        work += std::conj(f_q_drive[static_cast<size_t>(i)]) * pt.q[static_cast<size_t>(i)];
    }
    if (f_phi_drive_opt != nullptr && n_pe > 0) {
        for (int i = 0; i < n_pe; ++i) {
            const size_t gidx = static_cast<size_t>(n_pd + i);
            if (gidx < f_phi_drive_opt->size() && gidx < pt.phi.size()) {
                work += std::conj((*f_phi_drive_opt)[gidx]) * pt.phi[gidx];
            }
        }
    }
    for (int i = 0; i < pencil.n_u && i < static_cast<int>(f_u_drive.size()); ++i) {
        work += std::conj(f_u_drive[static_cast<size_t>(i)]) * pt.u[static_cast<size_t>(i)];
    }
    pt.absorbed_power_w = -0.5 * omega_rad_s * work.imag();
    return pt;
}

std::vector<Complex> scaled_driven_rhs_columns(
    const CoupledMagnonPolaronPencil &pencil, const std::vector<Complex> &f_q,
    const std::vector<Complex> &f_u, bool susceptibility,
    const std::vector<Complex> *f_phi_opt)
{
    const size_t n = static_cast<size_t>(pencil.n_aug());
    const size_t offset_phi = static_cast<size_t>(pencil.n_q);
    const size_t offset_u = static_cast<size_t>(pencil.n_q + pencil.n_phi + pencil.n_p);
    const int n_pd = (pencil.n_phi_demag > 0 || pencil.n_phi_e > 0) ? pencil.n_phi_demag : pencil.n_phi;
    const double inv_e = 1.0 / pencil.scales.e_scale_j;
    std::vector<Complex> rhs((susceptibility ? 4u : 1u) * n);
    for (size_t i = 0; i < f_q.size(); ++i) rhs[i] = inv_e * f_q[i];
    if (f_phi_opt != nullptr && pencil.n_phi_e > 0) {
        const double sc_pe = inv_e * pencil.scales.phi_e_ref_v;
        for (int a = 0; a < pencil.n_phi_e; ++a) {
            const size_t idx = static_cast<size_t>(n_pd + a);
            if (idx < f_phi_opt->size()) {
                rhs[offset_phi + idx] = sc_pe * (*f_phi_opt)[idx];
            }
        }
    }
    for (size_t i = 0; i < f_u.size(); ++i) rhs[offset_u + i] = inv_e * pencil.scales.u_ref_m * f_u[i];
    if (susceptibility) {
        for (size_t c = 0; c < 3; ++c) {
            const auto &b = pencil.uniform_rf.loads[c];
            for (size_t i = 0; i < b.size(); ++i) rhs[(c + 1) * n + i] = inv_e * b[i];
        }
    }
    return rhs;
}

bool certify_driven_column(
    const CoupledMagnonPolaronPencil &pencil, double omega, const Complex *solution,
    size_t column, const std::vector<Complex> &f_q, const std::vector<Complex> &f_u,
    double residual_tol, double *susceptibility_record, UnscaledDrivenResponsePoint &authored,
    std::string &error, const std::vector<Complex> *f_phi_opt)
{
    const Complex *phi = solution + pencil.n_q;
    const Complex *p = phi + pencil.n_phi;
    const Complex *u = p + pencil.n_p;
    const std::vector<Complex> p_tilde(p, u);
    const std::vector<Complex> no_force;
    auto point = unscale_and_certify_driven_point(
        pencil, omega, {solution, phi}, {phi, p}, {u, u + pencil.n_u},
        column == 0 ? f_q : pencil.uniform_rf.loads[column - 1],
        column == 0 ? f_u : no_force,
        column == 0 ? f_phi_opt : nullptr,
        pencil.n_p > 0 ? &p_tilde : nullptr);
    if (!std::isfinite(point.max_block_residual) ||
        (residual_tol > 0.0 && point.max_block_residual > residual_tol)) {
        error = "uncertified coupled driven RHS " + std::to_string(column) + " at " +
            std::to_string(omega / kTwoPi) + " Hz, unscaled block residual " +
            std::to_string(point.max_block_residual);
        return false;
    }
    if (column == 0) {
        authored = std::move(point);
    } else if (!pencil.uniform_rf.record_column(column - 1, point.q.data(), point.max_block_residual,
                                                kMu0, susceptibility_record)) {
        error = "invalid magnetic volume or moment in coupled susceptibility";
        return false;
    }
    return true;
}

BranchTrackingMetrics evaluate_m_track_overlap(
    const CoupledMagnonPolaronPencil &pencil,
    double omega_ref_rad_s,
    const UnscaledModeCertification &mode_a,
    const UnscaledModeCertification &mode_b)
{
    BranchTrackingMetrics m{};
    const double w = (omega_ref_rad_s > 0.0) ? omega_ref_rad_s : pencil.scales.omega_ref_rad_s;
    const double w2 = w * w;

    auto inner = [&](const UnscaledModeCertification &x, const UnscaledModeCertification &y,
                     double &mag_part, double &ph_part) -> Complex {
        Complex c_mag{0.0, 0.0};
        if (pencil.n_q > 0 && static_cast<int>(x.q.size()) == pencil.n_q &&
            static_cast<int>(y.q.size()) == pencil.n_q) {
            c_mag = w * pencil.M_G_qq.quadratic_form(x.q, y.q);
        }
        Complex c_ph{0.0, 0.0};
        if (pencil.n_u > 0 && static_cast<int>(x.u.size()) == pencil.n_u &&
            static_cast<int>(y.u.size()) == pencil.n_u) {
            c_ph = w2 * pencil.M_uu.quadratic_form(x.u, y.u);
        }
        mag_part = c_mag.real();
        ph_part = c_ph.real();
        return c_mag + c_ph;
    };

    double mag_a = 0.0, ph_a = 0.0, mag_b = 0.0, ph_b = 0.0, mag_ab = 0.0, ph_ab = 0.0;
    const double na = std::max(0.0, inner(mode_a, mode_a, mag_a, ph_a).real());
    const double nb = std::max(0.0, inner(mode_b, mode_b, mag_b, ph_b).real());
    const Complex ab = inner(mode_a, mode_b, mag_ab, ph_ab);

    m.mag_norm_j = std::max(0.0, mag_a);
    m.ph_norm_j = std::max(0.0, ph_a);
    m.total_norm_j = na;
    m.normalized_overlap = (na > 0.0 && nb > 0.0) ? std::min(1.0, std::abs(ab) / std::sqrt(na) / std::sqrt(nb)) : 0.0;
    return m;
}

std::vector<std::vector<int>> track_branches_m_track(
    const std::vector<const CoupledMagnonPolaronPencil *> &pencils,
    const std::vector<std::vector<UnscaledModeCertification>> &modes_per_k,
    double omega_ref_rad_s)
{
    const size_t nk = modes_per_k.size();
    std::vector<std::vector<int>> branch_ids(nk);
    if (nk == 0u) return branch_ids;

    branch_ids[0].resize(modes_per_k[0].size());
    std::iota(branch_ids[0].begin(), branch_ids[0].end(), 0);
    int next_branch_id = static_cast<int>(modes_per_k[0].size());

    for (size_t k = 1; k < nk; ++k) {
        const auto &prev = modes_per_k[k - 1];
        const auto &curr = modes_per_k[k];
        const CoupledMagnonPolaronPencil *pencil = (k < pencils.size()) ? pencils[k] : nullptr;
        branch_ids[k].assign(curr.size(), -1);
        if (pencil == nullptr || prev.empty() || curr.empty()) {
            for (size_t j = 0; j < curr.size(); ++j) {
                branch_ids[k][j] = next_branch_id++;
            }
            continue;
        }

        MTrackSweep pair;
        std::string error;
        std::vector<std::vector<uint32_t>> local;
        double used_reference = 0.0;
        if (!pair.append(*pencil, prev, prev.size(), error) ||
            !pair.append(*pencil, curr, curr.size(), error) ||
            !pair.finish(omega_ref_rad_s > 0 ? omega_ref_rad_s : pencil->scales.omega_ref_rad_s,
                         local, used_reference, error)) return {};
        for (size_t j = 0; j < curr.size(); ++j) {
            const size_t match = local.back()[j];
            branch_ids[k][j] = match < prev.size() ? branch_ids[k - 1][match] : next_branch_id++;
        }
    }
    return branch_ids;
}

// ============================================================================
// 3D Coupled Magnon-Polaron FEM Assembler (Open / Clamped / 3D Floquet Airbox)
// ============================================================================

#if FULLMAG_HAS_MFEM_STACK

bool assemble_coupled_magnon_polaron_3d(
    const FemMeshRuntimeState &parent_mesh_state,
    const MechanicalSubMeshSpace &mech_space,
    const std::vector<ElasticRegionMaterial> &materials,
    const MechanicalConstraintSet &constraints,
    const double *m0_parent_soa,
    const double *u0_mech_vdofs,
    const MagnonPolaron3DAssemblyOptions &opts,
    CoupledMagnonPolaronPencil &out_pencil,
    std::string &error)
{
    error.clear();
    out_pencil = CoupledMagnonPolaronPencil{};

    if (mech_space.owned_parent_mesh == nullptr || mech_space.submesh == nullptr) {
        error = "assemble_coupled_magnon_polaron_3d: uninitialized MechanicalSubMeshSpace";
        return false;
    }
    if (m0_parent_soa == nullptr) {
        error = "assemble_coupled_magnon_polaron_3d: certified equilibrium m0_parent_soa is null";
        return false;
    }
    if (u0_mech_vdofs == nullptr) {
        error = "assemble_coupled_magnon_polaron_3d: certified equilibrium u0_mech_vdofs is null";
        return false;
    }

    const mfem::Mesh &parent_mesh = *mech_space.owned_parent_mesh;
    const mfem::Mesh &submesh = *mech_space.submesh;
    const uint32_t n_parent_nodes = static_cast<uint32_t>(parent_mesh.GetNV());
    const uint32_t n_mech_nodes = static_cast<uint32_t>(submesh.GetNV());
    const bool use_th = opts.use_taylor_hood_p2_p1;
    const int u_order = use_th ? 2 : 1;

    mfem::H1_FECollection p1_fec(1, 3);
    mfem::FiniteElementSpace sub_p1_scalar_fes(const_cast<mfem::Mesh *>(&submesh), &p1_fec, 1);
    mfem::H1_FECollection u_fec(u_order, 3);
    mfem::FiniteElementSpace sub_u_scalar_fes(const_cast<mfem::Mesh *>(&submesh), &u_fec, 1);
    const int n_u_scalar = sub_u_scalar_fes.GetNDofs();
    const int n_mech_vdofs = 3 * n_u_scalar;
    const int n_p_scalar = use_th ? sub_p1_scalar_fes.GetNDofs() : 0;

    // Exact vertex -> scalar DOF map in u space (works identically for P1 and P2).
    out_pencil.u_fe_order = u_order;
    out_pencil.use_taylor_hood = use_th;
    out_pencil.u_vertex_to_scalar_dof.assign(n_mech_nodes, -1);
    for (uint32_t mv = 0; mv < n_mech_nodes; ++mv) {
        mfem::Array<int> vd;
        sub_u_scalar_fes.GetVertexDofs(static_cast<int>(mv), vd);
        if (vd.Size() > 0) {
            const int s = (vd[0] >= 0) ? vd[0] : (-1 - vd[0]);
            out_pencil.u_vertex_to_scalar_dof[mv] = s;
        }
    }

    // Physical coordinates of every scalar DOF of sub_u_scalar_fes (and sub_p1_scalar_fes).
    auto extract_scalar_dof_coords = [&](const mfem::FiniteElementSpace &sfes) -> std::vector<Vec3> {
        const int nds = sfes.GetNDofs();
        mfem::FiniteElementSpace vfes(
            const_cast<mfem::Mesh *>(&submesh), sfes.FEColl(), 3, mfem::Ordering::byVDIM);
        mfem::GridFunction nc(&vfes);
        if (submesh.GetNodes() != nullptr && sfes.FEColl()->GetOrder() == 1) {
            submesh.GetNodes(nc);
        } else {
            mfem::VectorFunctionCoefficient id_coeff(3, [](const mfem::Vector &x, mfem::Vector &y) { y = x; });
            nc.ProjectCoefficient(id_coeff);
        }
        std::vector<Vec3> coords(static_cast<size_t>(nds));
        for (int s = 0; s < nds; ++s) {
            coords[static_cast<size_t>(s)] = {
                nc(vfes.DofToVDof(s, 0)),
                nc(vfes.DofToVDof(s, 1)),
                nc(vfes.DofToVDof(s, 2)),
            };
        }
        return coords;
    };

    // Schoenberg-safe periodic DOF equivalence classes on submesh (supports P1, P2, and split interfaces!):
    // When periodic_axis_mask == 0, every scalar DOF is its own class (never merges split interface DOFs!).
    // When periodic_axis_mask != 0, wraps coordinates along periodic axes using parent_mesh bounds and
    // tags Schoenberg-split DOFs with their owning region-marker signature so side A and side B stay decoupled.
    std::array<double, 3> p_bmin{{1e300, 1e300, 1e300}};
    std::array<double, 3> p_bmax{{-1e300, -1e300, -1e300}};
    for (uint32_t pv = 0; pv < n_parent_nodes; ++pv) {
        const double *c = parent_mesh.GetVertex(static_cast<int>(pv));
        for (int d = 0; d < 3; ++d) {
            p_bmin[static_cast<size_t>(d)] = std::min(p_bmin[static_cast<size_t>(d)], c[d]);
            p_bmax[static_cast<size_t>(d)] = std::max(p_bmax[static_cast<size_t>(d)], c[d]);
        }
    }
    const double p_diag = std::max({p_bmax[0] - p_bmin[0], p_bmax[1] - p_bmin[1], p_bmax[2] - p_bmin[2], 1e-12});
    const double p_tol = std::max(1.0e-9 * p_diag, 1.0e-15);

    auto build_submesh_periodic_dof_map = [&](const mfem::FiniteElementSpace &sfes,
                                              const std::vector<Vec3> &coords,
                                              std::vector<int> &out_dof_to_pcls) -> int {
        const int nds = sfes.GetNDofs();
        out_dof_to_pcls.resize(static_cast<size_t>(nds));
        if (opts.periodic_axis_mask == 0u) {
            for (int s = 0; s < nds; ++s) out_dof_to_pcls[static_cast<size_t>(s)] = s;
            return nds;
        }
        std::vector<uint64_t> dof_region_sig(static_cast<size_t>(nds), 0ull);
        if (!mech_space.schoenberg_split_facets.empty()) {
            std::vector<std::set<uint32_t>> dof_markers(static_cast<size_t>(nds));
            mfem::Array<int> ed;
            for (int e = 0; e < submesh.GetNE(); ++e) {
                const uint32_t mk = static_cast<uint32_t>(submesh.GetAttribute(e));
                sfes.GetElementDofs(e, ed);
                for (int k = 0; k < ed.Size(); ++k) {
                    const int s = (ed[k] >= 0) ? ed[k] : (-1 - ed[k]);
                    if (s >= 0 && s < nds) dof_markers[static_cast<size_t>(s)].insert(mk);
                }
            }
            for (int s = 0; s < nds; ++s) {
                uint64_t h = 1469598103934665603ull;
                for (uint32_t mk : dof_markers[static_cast<size_t>(s)]) {
                    h ^= static_cast<uint64_t>(mk);
                    h *= 1099511628211ull;
                }
                dof_region_sig[static_cast<size_t>(s)] = h;
            }
        }
        struct PKey {
            int64_t ix, iy, iz;
            uint64_t sig;
            bool operator==(const PKey &o) const noexcept {
                return ix == o.ix && iy == o.iy && iz == o.iz && sig == o.sig;
            }
        };
        struct PKeyHash {
            size_t operator()(const PKey &k) const noexcept {
                uint64_t h = 1469598103934665603ull ^ k.sig;
                for (int64_t v : {k.ix, k.iy, k.iz}) {
                    h ^= static_cast<uint64_t>(v);
                    h *= 1099511628211ull;
                }
                return static_cast<size_t>(h);
            }
        };
        std::unordered_map<PKey, int, PKeyHash> map;
        map.reserve(static_cast<size_t>(nds) * 2u);
        int next_cls = 0;
        const double inv_q = 1.0 / p_tol;
        for (int s = 0; s < nds; ++s) {
            double c[3] = {coords[static_cast<size_t>(s)][0],
                           coords[static_cast<size_t>(s)][1],
                           coords[static_cast<size_t>(s)][2]};
            for (int d = 0; d < 3; ++d) {
                if ((opts.periodic_axis_mask & (1u << static_cast<uint32_t>(d))) != 0u) {
                    const double span = p_bmax[static_cast<size_t>(d)] - p_bmin[static_cast<size_t>(d)];
                    if (span > p_tol && std::abs(c[d] - p_bmax[static_cast<size_t>(d)]) <= p_tol) {
                        c[d] = p_bmin[static_cast<size_t>(d)];
                    }
                }
            }
            const PKey key{
                static_cast<int64_t>(std::llround((c[0] - p_bmin[0]) * inv_q)),
                static_cast<int64_t>(std::llround((c[1] - p_bmin[1]) * inv_q)),
                static_cast<int64_t>(std::llround((c[2] - p_bmin[2]) * inv_q)),
                dof_region_sig[static_cast<size_t>(s)],
            };
            auto it = map.find(key);
            if (it == map.end()) {
                map.emplace(key, next_cls);
                out_dof_to_pcls[static_cast<size_t>(s)] = next_cls++;
            } else {
                out_dof_to_pcls[static_cast<size_t>(s)] = it->second;
            }
        }
        return next_cls;
    };
    auto valid_anisotropy_fields = [&](const auto &fields) {
        return std::all_of(fields.begin(), fields.end(), [&](const auto &field) {
            return field.empty() || field.size() == n_parent_nodes;
        });
    };
    const auto &axes = opts.nodal_easy_axis;
    if (!valid_anisotropy_fields(opts.nodal_kc) || !valid_anisotropy_fields(opts.nodal_ku) ||
        !valid_anisotropy_fields(axes) || axes[0].size() != axes[1].size() || axes[0].size() != axes[2].size()) {
        error = "coupled FEM anisotropy fields must contain one value per parent vertex and all three axis components";
        return false;
    }

    // Map materials by element attribute marker
    std::unordered_map<uint32_t, const ElasticRegionMaterial *> mat_by_marker;
    double ms_ref = 0.0;
    double rho_ref = 0.0;
    for (const auto &mat : materials) {
        mat_by_marker[mat.element_marker] = &mat;
        if (mat.is_ferromagnet && mat.ms_a_m > 0.0 && ms_ref == 0.0) {
            ms_ref = mat.ms_a_m;
        }
        if (mat.density_kg_m3 > 0.0 && rho_ref == 0.0) {
            rho_ref = mat.density_kg_m3;
        }
    }
    if (ms_ref <= 0.0) ms_ref = 140.0e3;
    if (rho_ref <= 0.0) rho_ref = 5170.0;

    // 1. Periodic vertex identification & FM vertex mask (before building tangent frames so
    //    non-magnetic air/passive elastic vertices with m0 = 0 do not trigger false failures!)
    std::vector<int> parent_periodic_class;
    const int n_parent_periodic =
        build_periodic_vertex_map(parent_mesh, opts.periodic_axis_mask, parent_periodic_class);
    if (opts.require_explicit_periodic_pair_equivalence) {
        const auto &pairs = parent_mesh_state.periodic_node_pairs;
        if ((pairs.size() % 2u) != 0u) {
            error = "NEP exact periodic quotient requires flattened parent periodic_node_pairs with even length";
            return false;
        }
        std::vector<int> explicit_parent_class(static_cast<size_t>(n_parent_nodes));
        std::iota(explicit_parent_class.begin(), explicit_parent_class.end(), 0);
        for (size_t pair = 0; pair + 1u < pairs.size(); pair += 2u) {
            const uint32_t node_a = pairs[pair];
            const uint32_t node_b = pairs[pair + 1u];
            if (node_a >= n_parent_nodes || node_b >= n_parent_nodes || node_a == node_b) {
                error = "NEP exact periodic quotient found an invalid parent periodic node pair";
                return false;
            }
            join_equivalence_classes(
                explicit_parent_class, static_cast<int>(node_a), static_cast<int>(node_b));
        }
        for (int &equivalence_class : explicit_parent_class) {
            equivalence_class = equivalence_root(explicit_parent_class, equivalence_class);
        }
        if (!same_equivalence_partition(
                parent_periodic_class, explicit_parent_class, "parent magnetic", error)) {
            return false;
        }
    }

    // Identify FM vertices (vertices belonging to any FM element in submesh)
    std::vector<uint8_t> parent_is_fm_node(n_parent_nodes, 0u);
    std::vector<uint8_t> parent_elem_is_fm(static_cast<size_t>(parent_mesh.GetNE()), 0u);
    for (int e = 0; e < submesh.GetNE(); ++e) {
        const uint32_t marker = static_cast<uint32_t>(submesh.GetAttribute(e));
        auto it = mat_by_marker.find(marker);
        if (it != mat_by_marker.end() && it->second->is_ferromagnet) {
            const uint32_t pe = mech_space.mech_elem_to_parent[static_cast<size_t>(e)];
            if (pe < parent_elem_is_fm.size()) {
                parent_elem_is_fm[pe] = 1u;
            }
            mfem::Array<int> ev;
            submesh.GetElementVertices(e, ev);
            for (int a = 0; a < ev.Size(); ++a) {
                const uint32_t pv = mech_space.mech_vertex_to_parent[static_cast<size_t>(ev[a])];
                if (pv < n_parent_nodes) {
                    parent_is_fm_node[pv] = 1u;
                }
            }
        }
    }

    // 2. Build tangent frames strictly on active FM vertices (air/passive get benign identity frame)
    if (!build_tangent_frames_masked(
            m0_parent_soa, n_parent_nodes, &parent_is_fm_node, out_pencil.tangent_frames, error)) {
        return false;
    }

    if (opts.require_explicit_periodic_pair_equivalence) {
        // Equal tangent coefficients must reconstruct the same physical
        // direction at periodic copies. Nearly equal m0 can select different
        // reference axes at the tangent-frame construction threshold.
        std::vector<uint32_t> frame_anchor(
            static_cast<size_t>(n_parent_periodic), n_parent_nodes);
        const auto agree = [](const Vec3 &a, const Vec3 &b) {
            for (size_t component = 0; component < a.size(); ++component) {
                if (std::abs(a[component] - b[component]) > 1.0e-7) return false;
            }
            return true;
        };
        for (uint32_t node = 0; node < n_parent_nodes; ++node) {
            if (!parent_is_fm_node[node]) continue;
            uint32_t &anchor =
                frame_anchor[static_cast<size_t>(parent_periodic_class[node])];
            if (anchor == n_parent_nodes) {
                anchor = node;
                continue;
            }
            const auto &reference = out_pencil.tangent_frames[anchor];
            const auto &frame = out_pencil.tangent_frames[node];
            if (!agree(reference.m0, frame.m0) || !agree(reference.e1, frame.e1) ||
                !agree(reference.e2, frame.e2)) {
                error = "NEP periodic magnetic tangent frames disagree at parent nodes " +
                    std::to_string(anchor) + " and " + std::to_string(node);
                return false;
            }
        }
    }

    // Assign compact reduced FM node indices (respecting periodic equivalence)
    std::vector<int> periodic_class_to_fm_red(static_cast<size_t>(n_parent_periodic), -1);
    out_pencil.full_fm_node_to_reduced.assign(n_parent_nodes, -1);
    int n_fm_red = 0;
    for (uint32_t pv = 0; pv < n_parent_nodes; ++pv) {
        if (!parent_is_fm_node[pv]) continue;
        const int pcls = parent_periodic_class[pv];
        int red = periodic_class_to_fm_red[static_cast<size_t>(pcls)];
        if (red < 0) {
            red = n_fm_red++;
            periodic_class_to_fm_red[static_cast<size_t>(pcls)] = red;
        }
        out_pencil.full_fm_node_to_reduced[pv] = red;
    }

    // Assign compact free mechanical DOF indices (respecting periodic equivalence AND eliminating
    // essential Dirichlet BCs + optional component freeze mask so ZERO spurious eigenvalues exist!)
    const std::vector<Vec3> u_dof_coords = extract_scalar_dof_coords(sub_u_scalar_fes);
    std::vector<int> u_dof_to_pcls;
    const int n_u_periodic = build_submesh_periodic_dof_map(sub_u_scalar_fes, u_dof_coords, u_dof_to_pcls);
    if (opts.require_explicit_periodic_pair_equivalence) {
        if (u_order != 1 || opts.use_taylor_hood_p2_p1 ||
            mech_space.mech_vertex_to_parent.size() != static_cast<size_t>(n_mech_nodes)) {
            error = "NEP exact periodic displacement quotient requires P1 mechanics and a complete mechanical-to-parent vertex map";
            return false;
        }
        std::vector<std::vector<int>> parent_to_mech_vertices(static_cast<size_t>(n_parent_nodes));
        for (uint32_t mv = 0; mv < n_mech_nodes; ++mv) {
            const uint32_t pv = mech_space.mech_vertex_to_parent[static_cast<size_t>(mv)];
            if (pv >= n_parent_nodes) {
                error = "NEP exact periodic displacement quotient found an out-of-range mechanical-to-parent vertex mapping";
                return false;
            }
            parent_to_mech_vertices[static_cast<size_t>(pv)].push_back(static_cast<int>(mv));
        }

        std::vector<int> explicit_mech_class(static_cast<size_t>(n_mech_nodes));
        std::iota(explicit_mech_class.begin(), explicit_mech_class.end(), 0);
        const auto &pairs = parent_mesh_state.periodic_node_pairs;
        for (size_t pair = 0; pair + 1u < pairs.size(); pair += 2u) {
            const uint32_t node_a = pairs[pair];
            const uint32_t node_b = pairs[pair + 1u];
            const auto &mech_a = parent_to_mech_vertices[static_cast<size_t>(node_a)];
            const auto &mech_b = parent_to_mech_vertices[static_cast<size_t>(node_b)];
            if (mech_a.empty() && mech_b.empty()) continue;
            if (mech_a.empty() || mech_b.empty()) {
                error = "NEP exact periodic displacement quotient found a periodic parent pair with only one mechanical endpoint";
                return false;
            }
            if (mech_a.size() != 1u || mech_b.size() != 1u) {
                error = "NEP exact periodic P1 displacement quotient does not support a periodic seam endpoint split across a Schoenberg interface";
                return false;
            }
            join_equivalence_classes(explicit_mech_class, mech_a.front(), mech_b.front());
        }

        mfem::Array<int> vertex_dofs;
        std::vector<int> scalar_dof_to_mech_vertex(static_cast<size_t>(n_u_scalar), -1);
        std::vector<int> explicit_mech_dof_class(static_cast<size_t>(n_u_scalar), -1);
        for (uint32_t mv = 0; mv < n_mech_nodes; ++mv) {
            sub_u_scalar_fes.GetVertexDofs(static_cast<int>(mv), vertex_dofs);
            if (vertex_dofs.Size() != 1) {
                error = "NEP exact periodic P1 displacement quotient expected one MFEM scalar vertex DOF per mechanical vertex";
                return false;
            }
            const int scalar_dof = (vertex_dofs[0] >= 0) ? vertex_dofs[0] : (-1 - vertex_dofs[0]);
            if (scalar_dof < 0 || scalar_dof >= n_u_scalar ||
                scalar_dof_to_mech_vertex[static_cast<size_t>(scalar_dof)] != -1) {
                error = "NEP exact periodic P1 displacement quotient found an invalid or repeated MFEM vertex DOF";
                return false;
            }
            scalar_dof_to_mech_vertex[static_cast<size_t>(scalar_dof)] = static_cast<int>(mv);
            explicit_mech_dof_class[static_cast<size_t>(scalar_dof)] =
                equivalence_root(explicit_mech_class, static_cast<int>(mv));
        }
        if (std::find(scalar_dof_to_mech_vertex.begin(), scalar_dof_to_mech_vertex.end(), -1) !=
            scalar_dof_to_mech_vertex.end()) {
            error = "NEP exact periodic P1 displacement quotient found a scalar DOF without a mechanical vertex";
            return false;
        }
        if (!same_equivalence_partition(
                u_dof_to_pcls, explicit_mech_dof_class, "P1 displacement", error)) {
            return false;
        }
    }

    std::vector<uint8_t> mech_vdof_essential(static_cast<size_t>(n_mech_vdofs), 0u);
    for (int d : constraints.essential_dofs) {
        if (d >= 0 && d < n_mech_vdofs) {
            mech_vdof_essential[static_cast<size_t>(d)] = 1u;
        }
    }
    if (opts.freeze_u_component_mask != 0u) {
        for (int s = 0; s < n_u_scalar; ++s) {
            for (int c = 0; c < 3; ++c) {
                if ((opts.freeze_u_component_mask & (1u << static_cast<uint32_t>(c))) != 0u) {
                    mech_vdof_essential[static_cast<size_t>(3 * s + c)] = 1u;
                }
            }
        }
    }

    // Propagate essential constraint across periodic equivalence classes
    std::vector<std::array<uint8_t, 3>> pcls_u_essential(
        static_cast<size_t>(n_u_periodic), {0u, 0u, 0u});
    for (int s = 0; s < n_u_scalar; ++s) {
        const int pcls = u_dof_to_pcls[static_cast<size_t>(s)];
        for (int c = 0; c < 3; ++c) {
            if (mech_vdof_essential[static_cast<size_t>(3 * s + c)]) {
                pcls_u_essential[static_cast<size_t>(pcls)][static_cast<size_t>(c)] = 1u;
            }
        }
    }

    std::vector<std::array<int, 3>> pcls_to_u_free(
        static_cast<size_t>(n_u_periodic), {-1, -1, -1});
    out_pencil.full_u_dof_to_free.assign(static_cast<size_t>(n_mech_vdofs), -1);
    int n_u_free = 0;
    for (int s = 0; s < n_u_scalar; ++s) {
        const int pcls = u_dof_to_pcls[static_cast<size_t>(s)];
        for (int c = 0; c < 3; ++c) {
            const int full_d = 3 * s + c;
            if (pcls_u_essential[static_cast<size_t>(pcls)][static_cast<size_t>(c)]) {
                continue;
            }
            int fd = pcls_to_u_free[static_cast<size_t>(pcls)][static_cast<size_t>(c)];
            if (fd < 0) {
                fd = n_u_free++;
                pcls_to_u_free[static_cast<size_t>(pcls)][static_cast<size_t>(c)] = fd;
            }
            out_pencil.full_u_dof_to_free[static_cast<size_t>(full_d)] = fd;
        }
    }

    // Assign compact continuous P1 pressure DOFs when Taylor-Hood P2/P1 is enabled.
    int n_p_free = 0;
    out_pencil.full_p_dof_to_free.clear();
    if (use_th) {
        const std::vector<Vec3> p_dof_coords = extract_scalar_dof_coords(sub_p1_scalar_fes);
        std::vector<int> p_dof_to_pcls;
        const int n_p_periodic = build_submesh_periodic_dof_map(sub_p1_scalar_fes, p_dof_coords, p_dof_to_pcls);
        std::vector<int> pcls_to_p_free(static_cast<size_t>(n_p_periodic), -1);
        out_pencil.full_p_dof_to_free.assign(static_cast<size_t>(n_p_scalar), -1);
        for (int s = 0; s < n_p_scalar; ++s) {
            const int pcls = p_dof_to_pcls[static_cast<size_t>(s)];
            int pd = pcls_to_p_free[static_cast<size_t>(pcls)];
            if (pd < 0) {
                pd = n_p_free++;
                pcls_to_p_free[static_cast<size_t>(pcls)] = pd;
            }
            out_pencil.full_p_dof_to_free[static_cast<size_t>(s)] = pd;
        }
    }

    // Assign compact magnetostatic potential phi DOFs (if demag enabled)
    std::vector<int> parent_to_phi_free(n_parent_nodes, -1);
    std::vector<int> airbox_outer_bdr_elems;
    int n_phi_free = 0;
    bool phi_gauge_pin_applied = false;
    if (opts.include_demag) {
        auto is_periodic_bdr_attr = [&](int attr) -> bool {
            return std::find(opts.periodic_bdr_attrs.begin(),
                             opts.periodic_bdr_attrs.end(),
                             attr) != opts.periodic_bdr_attrs.end();
        };
        if ((opts.airbox_dirichlet_outer || opts.airbox_robin_beta > 0.0) &&
            opts.periodic_axis_mask != 0x7u) {
            if (opts.airbox_outer_bdr_attr > 0) {
                // Canonical boundary-attribute match (works for BOTH box AND spherical airboxes!)
                for (int be = 0; be < parent_mesh.GetNBE(); ++be) {
                    const int attr = parent_mesh.GetBdrAttribute(be);
                    if (attr == opts.airbox_outer_bdr_attr && !is_periodic_bdr_attr(attr)) {
                        airbox_outer_bdr_elems.push_back(be);
                    }
                }
            } else {
                // Synthetic probe fallback: axis-aligned non-periodic bounding-box planes
                std::array<double, 3> bmin{{1e300, 1e300, 1e300}};
                std::array<double, 3> bmax{{-1e300, -1e300, -1e300}};
                for (uint32_t pv = 0; pv < n_parent_nodes; ++pv) {
                    const double *c = parent_mesh.GetVertex(static_cast<int>(pv));
                    for (int d = 0; d < 3; ++d) {
                        bmin[static_cast<size_t>(d)] = std::min(bmin[static_cast<size_t>(d)], c[d]);
                        bmax[static_cast<size_t>(d)] = std::max(bmax[static_cast<size_t>(d)], c[d]);
                    }
                }
                const double max_s = std::max({bmax[0] - bmin[0], bmax[1] - bmin[1], bmax[2] - bmin[2]});
                const double tol = std::max(1.0e-10 * max_s, 1.0e-15);
                for (int be = 0; be < parent_mesh.GetNBE(); ++be) {
                    mfem::Array<int> bverts;
                    parent_mesh.GetBdrElementVertices(be, bverts);
                    bool on_nonperiodic_cap = false;
                    for (int d = 0; d < 3; ++d) {
                        if ((opts.periodic_axis_mask & (1u << static_cast<uint32_t>(d))) != 0u) continue;
                        bool all_min = true, all_max = true;
                        for (int a = 0; a < bverts.Size(); ++a) {
                            const double *c = parent_mesh.GetVertex(bverts[a]);
                            if (std::abs(c[d] - bmin[static_cast<size_t>(d)]) > tol) all_min = false;
                            if (std::abs(c[d] - bmax[static_cast<size_t>(d)]) > tol) all_max = false;
                        }
                        if (all_min || all_max) {
                            on_nonperiodic_cap = true;
                            break;
                        }
                    }
                    if (on_nonperiodic_cap) {
                        airbox_outer_bdr_elems.push_back(be);
                    }
                }
            }
            if (airbox_outer_bdr_elems.empty() && opts.periodic_axis_mask != 0x7u) {
                error = "assemble_coupled_magnon_polaron_3d: airbox outer " +
                        std::string(opts.airbox_dirichlet_outer ? "Dirichlet" : "Robin") +
                        " BC matched zero outer boundary facets (airbox_outer_bdr_attr=" +
                        std::to_string(opts.airbox_outer_bdr_attr) + ", periodic_axis_mask=" +
                        std::to_string(opts.periodic_axis_mask) + ")";
                return false;
            }
        }

        std::vector<uint8_t> pcls_phi_dirichlet(static_cast<size_t>(n_parent_periodic), 0u);
        if (opts.airbox_dirichlet_outer) {
            for (int be : airbox_outer_bdr_elems) {
                mfem::Array<int> bverts;
                parent_mesh.GetBdrElementVertices(be, bverts);
                for (int a = 0; a < bverts.Size(); ++a) {
                    const uint32_t pv = static_cast<uint32_t>(bverts[a]);
                    if (pv < n_parent_nodes) {
                        pcls_phi_dirichlet[static_cast<size_t>(parent_periodic_class[pv])] = 1u;
                    }
                }
            }
        }
        // Prevent singular homogeneous Neumann P_phi(k=0) gauge nullspace:
        // when k == 0 and neither outer Dirichlet vertices nor actual Robin boundary facets
        // were matched (e.g. 2D-periodic film Neumann or 3D-periodic 0x7), pin a single gauge
        // reference potential phi(x_0) = 0 on a non-FM / boundary vertex.
        const double k_norm_sq =
            opts.k_rad_per_m[0] * opts.k_rad_per_m[0] +
            opts.k_rad_per_m[1] * opts.k_rad_per_m[1] +
            opts.k_rad_per_m[2] * opts.k_rad_per_m[2];
        const bool any_dirichlet_pinned =
            std::any_of(pcls_phi_dirichlet.begin(), pcls_phi_dirichlet.end(),
                        [](uint8_t v) { return v != 0u; });
        const bool will_assemble_robin =
            (opts.airbox_robin_beta > 0.0 && !opts.airbox_dirichlet_outer && !airbox_outer_bdr_elems.empty());
        if (k_norm_sq == 0.0 && !any_dirichlet_pinned && !will_assemble_robin &&
            n_parent_periodic > 0) {
            int gauge_pcls = 0;
            for (uint32_t pv = 0; pv < n_parent_nodes; ++pv) {
                if (!parent_is_fm_node[pv]) {
                    gauge_pcls = parent_periodic_class[pv];
                    break;
                }
            }
            pcls_phi_dirichlet[static_cast<size_t>(gauge_pcls)] = 1u;
            phi_gauge_pin_applied = true;
        }
        std::vector<int> pcls_to_phi(static_cast<size_t>(n_parent_periodic), -1);
        for (uint32_t pv = 0; pv < n_parent_nodes; ++pv) {
            const int pcls = parent_periodic_class[pv];
            if (pcls_phi_dirichlet[static_cast<size_t>(pcls)]) continue;
            int pd = pcls_to_phi[static_cast<size_t>(pcls)];
            if (pd < 0) {
                pd = n_phi_free++;
                pcls_to_phi[static_cast<size_t>(pcls)] = pd;
            }
            parent_to_phi_free[pv] = pd;
        }
    }
    out_pencil.assembled_airbox_outer_facets = static_cast<int>(airbox_outer_bdr_elems.size());
    out_pencil.phi_gauge_pin_applied = phi_gauge_pin_applied;

    const int n_q = 2 * n_fm_red;
    out_pencil.n_q = n_q;
    out_pencil.n_phi_demag = n_phi_free;
    out_pencil.n_phi_e = 0;
    out_pencil.n_phi = n_phi_free;
    out_pencil.n_p = n_p_free;
    out_pencil.n_u = n_u_free;
    std::vector<std::array<double, 2>> equilibrium_tangent_gradient(
        static_cast<size_t>(n_fm_red), {0.0, 0.0});
    std::vector<double> equilibrium_lumped_ms(static_cast<size_t>(n_fm_red), 0.0);
    std::vector<double> equilibrium_lumped_field_scale(static_cast<size_t>(n_fm_red), 0.0);
    // Infinitesimal rotations of a free, nonperiodic body have zero symmetric
    // strain. Lattice rotation and Nanson shape rotation can lift these modes
    // and must be excluded here.
    if (n_u_scalar > 0 && n_u_free == n_mech_vdofs && opts.periodic_axis_mask == 0u &&
        opts.k_rad_per_m == std::array<double, 3>{} &&
        std::none_of(materials.begin(), materials.end(), [&](const auto &m) {
            if (!m.is_ferromagnet) return false;
            const bool lifts_via_lattice_rot = m.include_lattice_rotation &&
                (m.ku1_j_m3 != 0.0 || m.ku2_j_m3 != 0.0 || m.has_cubic_anisotropy() ||
                 std::any_of(opts.nodal_ku.begin(), opts.nodal_ku.end(), [](const auto &v) { return !v.empty(); }) ||
                 std::any_of(opts.nodal_kc.begin(), opts.nodal_kc.end(), [](const auto &v) { return !v.empty(); }));
            const bool lifts_via_shape_rot = m.include_shape_rotation &&
                (m.ms_a_m > 0.0 || !opts.nodal_ms.empty());
            return lifts_via_lattice_rot || lifts_via_shape_rot;
        })) {
        const Vec3 origin = u_dof_coords[0];
        out_pencil.free_rigid_rotations.assign(3, std::vector<double>(static_cast<size_t>(n_u_free), 0.0));
        for (int s = 0; s < n_u_scalar; ++s) {
            const Vec3 &pos = u_dof_coords[static_cast<size_t>(s)];
            for (int axis = 0; axis < 3; ++axis) {
                const int a = (axis + 1) % 3, b = (axis + 2) % 3;
                auto &rotation = out_pencil.free_rigid_rotations[static_cast<size_t>(axis)];
                rotation[static_cast<size_t>(out_pencil.full_u_dof_to_free[static_cast<size_t>(3 * s + a)])] =
                    origin[static_cast<size_t>(b)] - pos[static_cast<size_t>(b)];
                rotation[static_cast<size_t>(out_pencil.full_u_dof_to_free[static_cast<size_t>(3 * s + b)])] =
                    pos[static_cast<size_t>(a)] - origin[static_cast<size_t>(a)];
            }
        }
    }

    out_pencil.k_rad_per_m = opts.k_rad_per_m;
    out_pencil.gamma0_m_a_s = opts.gamma0_m_a_s;
    out_pencil.magnetic_a_qq_included_h_mel0 = opts.magnetic_a_qq_includes_h_mel0;
    out_pencil.ms_ref_a_m = ms_ref;
    out_pencil.rho_ref_kg_m3 = rho_ref;

    ComplexCsrBuilder b_Aqq(n_q, n_q);
    ComplexCsrBuilder b_Gqq(n_q, n_q);
    ComplexCsrBuilder b_Dqq(n_q, n_q);
    ComplexCsrBuilder b_Dqu(n_q, n_u_free);
    ComplexCsrBuilder b_MGqq(n_q, n_q);
    ComplexCsrBuilder b_Aqu(n_q, n_u_free);
    ComplexCsrBuilder b_Kuu(n_u_free, n_u_free);
    ComplexCsrBuilder b_Duu(n_u_free, n_u_free);
    ComplexCsrBuilder b_Muu(n_u_free, n_u_free);
    ComplexCsrBuilder b_Bpu(n_p_free, n_u_free);
    ComplexCsrBuilder b_Cpp(n_p_free, n_p_free);
    ComplexCsrBuilder b_Pphi(n_phi_free, n_phi_free);
    ComplexCsrBuilder b_Aphiq(n_phi_free, n_q);

    auto *fields = opts.harmonic_elements;
    const bool need_stress = fields && fields->need_stress;
    // CSR indices are signed 32-bit. P2 Hex27 tensor rows have at most 27 * 3 columns.
    const int max_cols_per_row = (u_order == 2) ? (27 * 3) : (8 * 3);
    if (fields && submesh.GetNE() > (std::numeric_limits<int>::max() - 1) / (6 * max_cols_per_row)) {
        error = "FEM harmonic element projection exceeds 32-bit sparse indexing";
        return false;
    }
    const int tensor_rows = fields ? 6 * submesh.GetNE() : 0;
    ComplexCsrBuilder b_strain(tensor_rows, n_u_free);
    ComplexCsrBuilder b_sigma(need_stress ? tensor_rows : 0, n_q);
    ComplexCsrBuilder b_press((need_stress && use_th) ? submesh.GetNE() : 0, n_p_free);
    if (need_stress) fields->material_index.resize(static_cast<size_t>(submesh.GetNE()));

    bool any_damping = false;
    if (opts.assemble_uniform_rf) out_pencil.uniform_rf.resize(out_pencil.n_q);
    double fm_volume = 0.0;

    // 3. Assemble mechanical + Taylor-Hood (B_pu, C_pp) + magnetic + disjoint magnetoelastic + cross-coupling on Omega_mech
    const std::array<double, 3> &kvec = opts.k_rad_per_m;

    for (int e = 0; e < submesh.GetNE(); ++e) {
        const uint32_t marker = static_cast<uint32_t>(submesh.GetAttribute(e));
        auto it_mat = mat_by_marker.find(marker);
        if (it_mat == mat_by_marker.end()) {
            error = "assemble_coupled_magnon_polaron_3d: missing ElasticRegionMaterial for marker " +
                    std::to_string(marker);
            return false;
        }
        const ElasticRegionMaterial &base_mat = *it_mat->second;
        ElasticRegionMaterial mat = base_mat;

        const mfem::Geometry::Type elem_geom = submesh.GetElementGeometry(e);
        if (!use_th && elem_geom == mfem::Geometry::TETRAHEDRON && mat.nu_eff >= 0.48 - 1e-12) {
            error =
                "tet4_volumetric_locking_blocked_for_nu_ge_0_48: linear Tet4 spectral assembly "
                "with nu_eff >= 0.48 is blocked due to volumetric locking; enable Taylor-Hood P2/P1";
            return false;
        }
        if (use_th && (!mat.has_volumetric_split || !(mat.lambda_split_pa > 0.0))) {
            error =
                "assemble_coupled_magnon_polaron_3d: Taylor-Hood P2/P1 requires strictly positive "
                "volumetric split lambda_split_pa on every mechanical region";
            return false;
        }

        mfem::ElementTransformation *tr = sub_u_scalar_fes.GetElementTransformation(e);
        const mfem::FiniteElement *fe_m = sub_p1_scalar_fes.GetFE(e);
        const mfem::FiniteElement *fe_u = sub_u_scalar_fes.GetFE(e);
        mfem::Array<int> edofs_m, edofs_u;
        sub_p1_scalar_fes.GetElementDofs(e, edofs_m);
        sub_u_scalar_fes.GetElementDofs(e, edofs_u);
        const int nd_m = edofs_m.Size();
        const int nd_u = edofs_u.Size();

        const int degree = mat.kc3_j_m3 != 0.0 || !opts.nodal_kc[2].empty() ? 8 :
                           mat.kc2_j_m3 != 0.0 || !opts.nodal_kc[1].empty() ? 6 : 0;
        const int q_order = degree == 0
            ? (2 * fe_u->GetOrder() + 2)
            : ((degree + 2) * fe_m->GetOrder() + fe_u->GetOrder() + 1);
        const mfem::IntegrationRule &ir = mfem::IntRules.Get(fe_u->GetGeomType(), q_order);

        mfem::Vector shape_m(nd_m);
        mfem::DenseMatrix dshape_m_ref(nd_m, 3);
        mfem::DenseMatrix dshape_m_phys(nd_m, 3);
        mfem::Vector shape_u(nd_u);
        mfem::DenseMatrix dshape_u_ref(nd_u, 3);
        mfem::DenseMatrix dshape_u_phys(nd_u, 3);

        // Resolve P1 magnetic/pressure nodal indices and P1/P2 displacement DOF indices.
        std::vector<uint32_t> parent_verts(static_cast<size_t>(nd_m));
        std::vector<int> q_red_nodes(static_cast<size_t>(nd_m), -1);
        std::vector<int> p_free_idx(static_cast<size_t>(nd_m), -1);
        for (int a = 0; a < nd_m; ++a) {
            const int mv = (edofs_m[a] >= 0) ? edofs_m[a] : (-1 - edofs_m[a]);
            const uint32_t pv = mech_space.mech_vertex_to_parent[static_cast<size_t>(mv)];
            parent_verts[static_cast<size_t>(a)] = pv;
            q_red_nodes[static_cast<size_t>(a)] = out_pencil.full_fm_node_to_reduced[pv];
            if (use_th) {
                p_free_idx[static_cast<size_t>(a)] = out_pencil.full_p_dof_to_free[static_cast<size_t>(mv)];
            }
        }
        std::vector<std::array<int, 3>> u_free_idx(static_cast<size_t>(nd_u), {-1, -1, -1});
        for (int a = 0; a < nd_u; ++a) {
            const int sd = (edofs_u[a] >= 0) ? edofs_u[a] : (-1 - edofs_u[a]);
            for (int c = 0; c < 3; ++c) {
                u_free_idx[static_cast<size_t>(a)][static_cast<size_t>(c)] =
                    out_pencil.full_u_dof_to_free[static_cast<size_t>(3 * sd + c)];
            }
        }

        using NodeStrain = std::array<std::array<Complex, 3>, 6>;
        using NodeMagStress = std::array<std::array<double, 2>, 6>;
        std::vector<NodeStrain> int_strain(fields ? static_cast<size_t>(nd_u) : 0u);
        std::vector<NodeMagStress> int_magnetic_stress(need_stress ? static_cast<size_t>(nd_m) : 0u);
        std::vector<double> int_pressure((need_stress && use_th) ? static_cast<size_t>(nd_m) : 0u, 0.0);
        double element_volume = 0.0;
        if (need_stress) fields->material_index[static_cast<size_t>(e)] = static_cast<size_t>(it_mat->second - materials.data());

        // Compute static equilibrium u0 gradient, strain eps0_voigt, rotation theta0, and m0 at each qp
        for (int q = 0; q < ir.GetNPoints(); ++q) {
            const mfem::IntegrationPoint &ip = ir.IntPoint(q);
            tr->SetIntPoint(&ip);
            const double w = ip.weight * tr->Weight();
            if (w == 0.0) continue;

            if (fields) element_volume += w;
            fe_m->CalcShape(ip, shape_m);
            fe_m->CalcDShape(ip, dshape_m_ref);
            mfem::Mult(dshape_m_ref, tr->InverseJacobian(), dshape_m_phys);

            if (use_th) {
                fe_u->CalcShape(ip, shape_u);
                fe_u->CalcDShape(ip, dshape_u_ref);
                mfem::Mult(dshape_u_ref, tr->InverseJacobian(), dshape_u_phys);
            } else {
                shape_u = shape_m;
                dshape_u_phys = dshape_m_phys;
            }

            if (mat.is_ferromagnet) {
                fm_volume += w;
            }

            // Shifted gradients D_k phi_a = grad(phi_a) - i * k * phi_a on BOTH P1 (magnetic) and P1/P2 (u) spaces
            std::vector<std::array<Complex, 3>> dk_phi_m(static_cast<size_t>(nd_m));
            for (int a = 0; a < nd_m; ++a) {
                const double sa = shape_m(a);
                for (int d = 0; d < 3; ++d) {
                    dk_phi_m[static_cast<size_t>(a)][static_cast<size_t>(d)] =
                        Complex(dshape_m_phys(a, d), -kvec[static_cast<size_t>(d)] * sa);
                }
            }
            std::vector<std::array<Complex, 3>> dk_phi_u(static_cast<size_t>(nd_u));
            for (int a = 0; a < nd_u; ++a) {
                const double sa = shape_u(a);
                for (int d = 0; d < 3; ++d) {
                    dk_phi_u[static_cast<size_t>(a)][static_cast<size_t>(d)] =
                        Complex(dshape_u_phys(a, d), -kvec[static_cast<size_t>(d)] * sa);
                }
            }

            // Interpolate m0, grad(m0), grad(u0), Ms, Aex, alpha at quadrature point (using P1 vertices)
            Vec3 m0_qp{0.0, 0.0, 0.0};
            Mat3 grad_m0{};
            Mat3 grad_u0{};
            double ms_qp = base_mat.ms_a_m;
            double aex_qp = opts.aex_uniform_j_m;
            const double gamma0_qp = (base_mat.gamma0_m_a_s > 0.0) ? base_mat.gamma0_m_a_s : opts.gamma0_m_a_s;
            double alpha_qp = opts.include_damping
                ? ((opts.alpha_uniform > 0.0) ? opts.alpha_uniform : base_mat.alpha_llg)
                : 0.0;
            Vec3 h_demag0_qp{0.0, 0.0, 0.0};

            if (!opts.nodal_ms.empty()) ms_qp = 0.0;
            if (!opts.nodal_aex.empty()) aex_qp = 0.0;
            if (opts.include_damping && !opts.nodal_alpha.empty()) alpha_qp = 0.0;

            for (int a = 0; a < nd_m; ++a) {
                const double sa = shape_m(a);
                const int mv = (edofs_m[a] >= 0) ? edofs_m[a] : (-1 - edofs_m[a]);
                const uint32_t pv = parent_verts[static_cast<size_t>(a)];
                const Vec3 &m_node = out_pencil.tangent_frames[pv].m0;
                for (int c = 0; c < 3; ++c) {
                    m0_qp[c] += sa * m_node[c];
                    const double u0_c = u0_mech_vdofs[3 * mv + c];
                    for (int d = 0; d < 3; ++d) {
                        grad_m0[c][d] += dshape_m_phys(a, d) * m_node[c];
                        grad_u0[c][d] += dshape_m_phys(a, d) * u0_c;
                    }
                }
                if (!opts.nodal_ms.empty() && pv < opts.nodal_ms.size()) {
                    ms_qp += sa * opts.nodal_ms[pv];
                }
                if (!opts.nodal_aex.empty() && pv < opts.nodal_aex.size()) {
                    aex_qp += sa * opts.nodal_aex[pv];
                }
                if (opts.include_damping && !opts.nodal_alpha.empty() && pv < opts.nodal_alpha.size()) {
                    alpha_qp += sa * opts.nodal_alpha[pv];
                }
                if (opts.h_demag0_soa.size() == 3u * n_parent_nodes) {
                    h_demag0_qp[0] += sa * opts.h_demag0_soa[pv];
                    h_demag0_qp[1] += sa * opts.h_demag0_soa[n_parent_nodes + pv];
                    h_demag0_qp[2] += sa * opts.h_demag0_soa[2u * n_parent_nodes + pv];
                }
            }
            // The input and adjoint moment share the pencil quadrature, spatial Ms,
            // nodal tangent frames and periodic reduction map.
            if (opts.assemble_uniform_rf && mat.is_ferromagnet && ms_qp > 0.0) {
                auto &probes = out_pencil.uniform_rf;
                probes.magnetic_volume_m3 += w;
                for (int a = 0; a < nd_m; ++a) {
                    const int qred = q_red_nodes[static_cast<size_t>(a)];
                    if (qred < 0) continue;
                    const auto &frame = out_pencil.tangent_frames[parent_verts[static_cast<size_t>(a)]];
                    const double weight = kMu0 * w * ms_qp * shape_m(a);
                    for (int axis = 0; axis < 3; ++axis) {
                        probes.loads[axis][static_cast<size_t>(2 * qred)] += weight * frame.e1[static_cast<size_t>(axis)];
                        probes.loads[axis][static_cast<size_t>(2 * qred + 1)] += weight * frame.e2[static_cast<size_t>(axis)];
                    }
                }
            }
            m0_qp = normalize3(m0_qp);

            if (mat.is_ferromagnet) {
                mat.ms_a_m = ms_qp;
                auto interpolate = [&](const std::vector<double> &field, double fallback) {
                    if (field.empty()) return fallback;
                    double value = 0.0;
                    for (int a = 0; a < nd_m; ++a) value += shape_m(a) * field[parent_verts[static_cast<size_t>(a)]];
                    return value;
                };
                mat.ku1_j_m3 = interpolate(opts.nodal_ku[0], base_mat.ku1_j_m3);
                mat.ku2_j_m3 = interpolate(opts.nodal_ku[1], base_mat.ku2_j_m3);
                mat.kc1_j_m3 = interpolate(opts.nodal_kc[0], base_mat.kc1_j_m3);
                mat.kc2_j_m3 = interpolate(opts.nodal_kc[1], base_mat.kc2_j_m3);
                mat.kc3_j_m3 = interpolate(opts.nodal_kc[2], base_mat.kc3_j_m3);
                if (!axes[0].empty()) {
                    Vec3 axis{interpolate(axes[0], 0.0), interpolate(axes[1], 0.0), interpolate(axes[2], 0.0)};
                    mat.easy_axis_lab = norm3(axis) > 1e-12 ? normalize3(axis) : base_mat.easy_axis_lab;
                }
            }

            // Engineering Voigt static strain eps0_voigt & axial rotation theta0 = 0.5 * curl(u0)
            const Vec6 eps0_voigt{
                grad_u0[0][0],
                grad_u0[1][1],
                grad_u0[2][2],
                grad_u0[1][2] + grad_u0[2][1],
                grad_u0[0][2] + grad_u0[2][0],
                grad_u0[0][1] + grad_u0[1][0],
            };
            const Vec3 theta0{
                0.5 * (grad_u0[2][1] - grad_u0[1][2]),
                0.5 * (grad_u0[0][2] - grad_u0[2][0]),
                0.5 * (grad_u0[1][0] - grad_u0[0][1]),
            };

            // ----------------------------------------------------------------
            // 3a. Mechanical blocks: M_uu, K_uu^el(k) [or K_red_uu], B_pu, C_pp, K_uu^rot(m0, k), D_uu(k)
            // ----------------------------------------------------------------
            const Mat6 &c_el_mat = use_th ? mat.c_red_lab : mat.c_lab;

            // Complex Voigt B_a(k) [6 x 3] for displacement node a in [0, nd_u)
            auto build_B = [&](int a) -> std::array<std::array<Complex, 3>, 6> {
                const auto &g = dk_phi_u[static_cast<size_t>(a)];
                constexpr Complex z{0.0, 0.0};
                return {{
                    {g[0], z, z},
                    {z, g[1], z},
                    {z, z, g[2]},
                    {z, g[2], g[1]},
                    {g[2], z, g[0]},
                    {g[1], g[0], z},
                }};
            };

            // Taylor-Hood mixed blocks:
            //   B_pu(a, J) = -int q_a^* (D_k . N_J) dV
            //   C_pp(a, b) = +int (1 / lambda_split) q_a^* q_b dV
            if (use_th) {
                const double inv_lam = 1.0 / mat.lambda_split_pa;
                for (int a = 0; a < nd_m; ++a) {
                    const double qa = shape_m(a);
                    if (need_stress) {
                        int_pressure[static_cast<size_t>(a)] += w * qa;
                    }
                    const int row_p = p_free_idx[static_cast<size_t>(a)];
                    if (row_p < 0) continue;
                    for (int b = 0; b < nd_m; ++b) {
                        const int col_p = p_free_idx[static_cast<size_t>(b)];
                        if (col_p < 0) continue;
                        b_Cpp.add(row_p, col_p, {w * inv_lam * qa * shape_m(b), 0.0});
                    }
                    for (int b = 0; b < nd_u; ++b) {
                        const auto &g = dk_phi_u[static_cast<size_t>(b)];
                        for (int cb = 0; cb < 3; ++cb) {
                            const int col_u = u_free_idx[static_cast<size_t>(b)][static_cast<size_t>(cb)];
                            if (col_u < 0) continue;
                            b_Bpu.add(row_p, col_u, (-w * qa) * g[static_cast<size_t>(cb)]);
                        }
                    }
                }
            }

            // Rotational stiffness K_rot_theta(m0) if lattice rotation active on FM element
            MelcherRotationalPointEval rot_eval{};
            const bool has_krot = mat.is_ferromagnet && mat.include_lattice_rotation &&
                                  (mat.ku1_j_m3 != 0.0 || mat.ku2_j_m3 != 0.0 || mat.has_cubic_anisotropy());
            if (has_krot) {
                rot_eval = evaluate_melcher_rotational_coupling(mat, m0_qp, theta0);
            }

            // v2.1 Nanson shape-rotation stiffness K_uu^shape(m0, k) & equilibrium derivative
            ShapeRotationPointEval shape_eval{};
            const bool has_shape_rot = mat.is_ferromagnet && mat.include_shape_rotation && (ms_qp > 0.0);
            std::vector<std::array<Complex, 3>> g_perp;
            if (has_shape_rot) {
                shape_eval = evaluate_shape_rotation_coupling(mat, m0_qp, grad_u0);
                g_perp.resize(static_cast<size_t>(nd_u));
                const Vec3 &n0 = mat.shape_normal_lab;
                for (int a = 0; a < nd_u; ++a) {
                    const auto &g = dk_phi_u[static_cast<size_t>(a)];
                    const Complex g_dot_n0 = g[0] * n0[0] + g[1] * n0[1] + g[2] * n0[2];
                    g_perp[static_cast<size_t>(a)] = {
                        g[0] - g_dot_n0 * n0[0],
                        g[1] - g_dot_n0 * n0[1],
                        g[2] - g_dot_n0 * n0[2],
                    };
                }
            }

            // v2.1 Barnett / EdH rotational Gilbert damping block D^rot(k)
            const bool has_barnett =
                opts.include_damping && mat.is_ferromagnet && mat.include_barnett_gyromagnetic &&
                (alpha_qp > 0.0) && (ms_qp > 0.0) && (gamma0_qp > 0.0);
            const double c_rot_barnett = has_barnett ? ((alpha_qp * kMu0 * ms_qp) / gamma0_qp) : 0.0;
            const bool need_curl_r = has_krot || has_barnett;

            auto build_m0_cross_R = [&](const std::array<std::array<Complex, 3>, 3> &R)
                -> std::array<std::array<Complex, 3>, 3> {
                std::array<std::array<Complex, 3>, 3> C{};
                for (int c = 0; c < 3; ++c) {
                    C[0][c] = m0_qp[1] * R[2][c] - m0_qp[2] * R[1][c];
                    C[1][c] = m0_qp[2] * R[0][c] - m0_qp[0] * R[2][c];
                    C[2][c] = m0_qp[0] * R[1][c] - m0_qp[1] * R[0][c];
                }
                return C;
            };

            const bool elem_has_eta_m = opts.include_damping && (mat.eta_m_per_s > 0.0);
            const bool elem_has_kv = opts.include_damping && mat.has_kelvin_voigt;
            const bool elem_has_rayleigh = opts.include_damping && (mat.rayleigh_beta_s > 0.0);
            if (elem_has_eta_m || elem_has_kv || elem_has_rayleigh || has_barnett) {
                any_damping = true;
            }

            for (int a = 0; a < nd_u; ++a) {
                const auto Ba = build_B(a);
                if (fields) {
                    for (int p = 0; p < 6; ++p)
                        for (int c = 0; c < 3; ++c) int_strain[static_cast<size_t>(a)][p][c] += w * Ba[p][c];
                }
                // Precompute C * Ba [6 x 3]
                std::array<std::array<Complex, 3>, 6> C_Ba{};
                for (int p = 0; p < 6; ++p) {
                    for (int c = 0; c < 3; ++c) {
                        Complex s{0.0, 0.0};
                        for (int r = 0; r < 6; ++r) {
                            s += c_el_mat[p][r] * Ba[r][c];
                        }
                        C_Ba[p][c] = s;
                    }
                }
                std::array<std::array<Complex, 3>, 6> Eta_Ba{};
                if (elem_has_kv) {
                    for (int p = 0; p < 6; ++p) {
                        for (int c = 0; c < 3; ++c) {
                            Complex s{0.0, 0.0};
                            for (int r = 0; r < 6; ++r) {
                                s += mat.eta_lab[p][r] * Ba[r][c];
                            }
                            Eta_Ba[p][c] = s;
                        }
                    }
                }

                // Rotational curl matrix R_a(k) [3 x 3] = 0.5 * (D_k phi_a) x (.)
                std::array<std::array<Complex, 3>, 3> Ra{};
                std::array<std::array<Complex, 3>, 3> Krot_Ra{};
                std::array<std::array<Complex, 3>, 3> Ca_barnett{};
                if (need_curl_r) {
                    const auto &g = dk_phi_u[static_cast<size_t>(a)];
                    constexpr Complex z{0.0, 0.0};
                    Ra = {{
                        {z, -0.5 * g[2], +0.5 * g[1]},
                        {+0.5 * g[2], z, -0.5 * g[0]},
                        {-0.5 * g[1], +0.5 * g[0], z},
                    }};
                    if (has_krot) {
                        for (int p = 0; p < 3; ++p) {
                            for (int c = 0; c < 3; ++c) {
                                Complex s{0.0, 0.0};
                                for (int r = 0; r < 3; ++r) {
                                    s += rot_eval.k_rot_theta[p][r] * Ra[r][c];
                                }
                                Krot_Ra[p][c] = s;
                            }
                        }
                    }
                    if (has_barnett) {
                        Ca_barnett = build_m0_cross_R(Ra);
                    }
                }

                for (int b = 0; b < nd_u; ++b) {
                    const auto Bb = build_B(b);
                    std::array<std::array<Complex, 3>, 3> Rb{};
                    std::array<std::array<Complex, 3>, 3> Cb_barnett{};
                    if (need_curl_r) {
                        const auto &g = dk_phi_u[static_cast<size_t>(b)];
                        constexpr Complex z{0.0, 0.0};
                        Rb = {{
                            {z, -0.5 * g[2], +0.5 * g[1]},
                            {+0.5 * g[2], z, -0.5 * g[0]},
                            {-0.5 * g[1], +0.5 * g[0], z},
                        }};
                        if (has_barnett) {
                            Cb_barnett = build_m0_cross_R(Rb);
                        }
                    }

                    Complex k_shape_ab{0.0, 0.0};
                    if (has_shape_rot) {
                        for (int p = 0; p < 3; ++p) {
                            Complex ks_gp{0.0, 0.0};
                            for (int r = 0; r < 3; ++r) {
                                ks_gp += shape_eval.k_ss_shape[p][r] *
                                         g_perp[static_cast<size_t>(b)][static_cast<size_t>(r)];
                            }
                            k_shape_ab += std::conj(g_perp[static_cast<size_t>(a)][static_cast<size_t>(p)]) * ks_gp;
                        }
                        k_shape_ab *= w;
                    }

                    const double m_ab = w * mat.density_kg_m3 * shape_u(a) * shape_u(b);
                    for (int ca = 0; ca < 3; ++ca) {
                        const int row_u = u_free_idx[static_cast<size_t>(a)][static_cast<size_t>(ca)];
                        if (row_u < 0) continue;
                        for (int cb = 0; cb < 3; ++cb) {
                            const int col_u = u_free_idx[static_cast<size_t>(b)][static_cast<size_t>(cb)];
                            if (col_u < 0) continue;

                            // Consistent mass M_uu
                            if (ca == cb) {
                                b_Muu.add(row_u, col_u, {m_ab, 0.0});
                                if (elem_has_eta_m) {
                                    b_Duu.add(row_u, col_u, {mat.eta_m_per_s * m_ab, 0.0});
                                }
                            }

                            // Elastic stiffness K_uu^el(k) = int B_a(k)^H C B_b(k) dV
                            Complex k_el{0.0, 0.0};
                            for (int p = 0; p < 6; ++p) {
                                k_el += std::conj(C_Ba[p][ca]) * Bb[p][cb];
                            }
                            k_el *= w;
                            Complex k_tot = k_el;

                            // Melcher rotational stiffness K_uu^rot(m0, k)
                            if (has_krot) {
                                Complex k_rot{0.0, 0.0};
                                for (int p = 0; p < 3; ++p) {
                                    k_rot += std::conj(Krot_Ra[p][ca]) * Rb[p][cb];
                                }
                                k_tot += w * k_rot;
                            }
                            // Nanson shape-rotation stiffness K_uu^shape(m0, k) = int B_s^H K_ss^shape B_s dV
                            if (has_shape_rot) {
                                const double n_ab = mat.shape_normal_lab[static_cast<size_t>(ca)] *
                                                    mat.shape_normal_lab[static_cast<size_t>(cb)];
                                k_tot += n_ab * k_shape_ab;
                            }
                            b_Kuu.add(row_u, col_u, k_tot);

                            // Damping: Kelvin-Voigt + Rayleigh beta * K_el + Barnett D_uu^Barnett
                            if (elem_has_kv) {
                                Complex d_kv{0.0, 0.0};
                                for (int p = 0; p < 6; ++p) {
                                    d_kv += std::conj(Eta_Ba[p][ca]) * Bb[p][cb];
                                }
                                b_Duu.add(row_u, col_u, w * d_kv);
                            }
                            if (elem_has_rayleigh) {
                                b_Duu.add(row_u, col_u, mat.rayleigh_beta_s * k_el);
                            }
                            if (has_barnett) {
                                Complex d_bar{0.0, 0.0};
                                for (int p = 0; p < 3; ++p) {
                                    d_bar += std::conj(Ca_barnett[p][ca]) * Cb_barnett[p][cb];
                                }
                                b_Duu.add(row_u, col_u, (w * c_rot_barnett) * d_bar);
                            }
                        }
                    }
                }
            }

            // ----------------------------------------------------------------
            // 3b. Magnetic & Disjoint Magnetoelastic blocks on FM elements ONLY
            // ----------------------------------------------------------------
            if (!mat.is_ferromagnet || ms_qp <= 0.0) {
                continue;
            }

            if (alpha_qp > 0.0) {
                any_damping = true;
            }

            // Static equilibrium field H_eff0 = H_ext + H_demag0 + H_ani0 + H_mel0(m0, u0)
            Vec3 neg_de_ani_dm{0.0, 0.0, 0.0};
            Mat3 hess_ani{};
            evaluate_magnetic_anisotropy_field_and_hessian(mat, m0_qp, neg_de_ani_dm, hess_ani);

            Vec3 neg_de_mel_dm{0.0, 0.0, 0.0};
            if (mat.mel_kind != MagnetostrictionKind::None) {
                double e_tmp = 0.0;
                evaluate_symmetric_mel_energy_and_neg_dm(mat, m0_qp, eps0_voigt, e_tmp, neg_de_mel_dm);
            }
            if (has_krot) {
                neg_de_mel_dm[0] += rot_eval.neg_de_rot_dm[0];
                neg_de_mel_dm[1] += rot_eval.neg_de_rot_dm[1];
                neg_de_mel_dm[2] += rot_eval.neg_de_rot_dm[2];
            }
            if (has_shape_rot) {
                neg_de_mel_dm[0] += shape_eval.neg_de_shape_dm[0];
                neg_de_mel_dm[1] += shape_eval.neg_de_shape_dm[1];
                neg_de_mel_dm[2] += shape_eval.neg_de_shape_dm[2];
            }

            const double mu0_ms = kMu0 * ms_qp;
            double grad_m0_sq = 0.0;
            for (int c = 0; c < 3; ++c) {
                for (int d = 0; d < 3; ++d) {
                    grad_m0_sq += grad_m0[c][d] * grad_m0[c][d];
                }
            }
            const double mu0_ms_hpar_mag =
                mu0_ms * (dot3(m0_qp, opts.h_ext_a_m) + dot3(m0_qp, h_demag0_qp)) +
                dot3(m0_qp, neg_de_ani_dm) - 2.0 * aex_qp * grad_m0_sq;
            const double mu0_ms_hpar_mel = dot3(m0_qp, neg_de_mel_dm);
            const Mat3 hess_mel = evaluate_d2_e_mel_dm2(mat, m0_qp, eps0_voigt, theta0);

            const double mu0_ms_hpar_for_mag =
                opts.magnetic_a_qq_includes_h_mel0 ? (mu0_ms_hpar_mag + mu0_ms_hpar_mel) : mu0_ms_hpar_mag;
            const double mu0_ms_hpar_for_mel =
                opts.magnetic_a_qq_includes_h_mel0 ? 0.0 : mu0_ms_hpar_mel;

            // Assemble the discrete first variation independently of the
            // modal Hessian.  This uses the same FE quadrature, m0, u0 strain,
            // supported Zeeman/demag, anisotropy, exchange, and magnetoelastic
            // terms as A_qq; mass-lumping maps the weak tangent gradient back
            // to an A/m torque diagnostic for the supplied equilibrium.
            const Vec3 h_static{
                opts.h_ext_a_m[0] + h_demag0_qp[0],
                opts.h_ext_a_m[1] + h_demag0_qp[1],
                opts.h_ext_a_m[2] + h_demag0_qp[2],
            };
            const Vec3 neg_de_static{
                neg_de_ani_dm[0] + neg_de_mel_dm[0],
                neg_de_ani_dm[1] + neg_de_mel_dm[1],
                neg_de_ani_dm[2] + neg_de_mel_dm[2],
            };
            const double h_static_norm = norm3(h_static);
            const double h_material_norm = (mu0_ms > 0.0) ? norm3(neg_de_static) / mu0_ms : 0.0;
            const double h_parallel_static = (mu0_ms > 0.0)
                ? (mu0_ms_hpar_mag + mu0_ms_hpar_mel) / mu0_ms
                : 0.0;
            const double h_static_scale = std::max({1.0, h_static_norm + h_material_norm,
                                                     std::abs(h_parallel_static)});
            for (int a = 0; a < nd_m; ++a) {
                const int qred = q_red_nodes[static_cast<size_t>(a)];
                if (qred < 0 || qred >= n_fm_red) continue;
                const NodalTangentFrame &frame =
                    out_pencil.tangent_frames[parent_verts[static_cast<size_t>(a)]];
                std::array<double, 3> weak_gradient{};
                for (int c = 0; c < 3; ++c) {
                    weak_gradient[static_cast<size_t>(c)] = -shape_m(a) *
                        (mu0_ms * h_static[static_cast<size_t>(c)] + neg_de_static[static_cast<size_t>(c)]);
                    for (int d = 0; d < 3; ++d) {
                        weak_gradient[static_cast<size_t>(c)] += 2.0 * aex_qp *
                            dshape_m_phys(a, d) * grad_m0[c][d];
                    }
                }
                equilibrium_tangent_gradient[static_cast<size_t>(qred)][0] += w *
                    (frame.e1[0] * weak_gradient[0] + frame.e1[1] * weak_gradient[1] + frame.e1[2] * weak_gradient[2]);
                equilibrium_tangent_gradient[static_cast<size_t>(qred)][1] += w *
                    (frame.e2[0] * weak_gradient[0] + frame.e2[1] * weak_gradient[1] + frame.e2[2] * weak_gradient[2]);
                const double lump = w * shape_m(a) * ms_qp;
                equilibrium_lumped_ms[static_cast<size_t>(qred)] += lump;
                equilibrium_lumped_field_scale[static_cast<size_t>(qred)] += lump * h_static_scale;
            }

            Mat3 local_stiff_3x3{};
            for (int r = 0; r < 3; ++r) {
                for (int c = 0; c < 3; ++c) {
                    const double diag_par = (r == c) ? (mu0_ms_hpar_for_mag + mu0_ms_hpar_for_mel) : 0.0;
                    local_stiff_3x3[r][c] = diag_par + hess_ani[r][c] + hess_mel[r][c];
                }
            }

            std::array<Mat3, 3> d_sigma_dm = evaluate_d_sigma_mag_dm(mat, m0_qp, theta0);
            if (has_shape_rot) {
                const std::array<Mat3, 3> d_sigma_shape = evaluate_d_sigma_shape_dm(mat, m0_qp, grad_u0);
                for (int r = 0; r < 3; ++r) {
                    for (int beta = 0; beta < 3; ++beta) {
                        for (int gamma = 0; gamma < 3; ++gamma) {
                            d_sigma_dm[static_cast<size_t>(r)][beta][gamma] +=
                                d_sigma_shape[static_cast<size_t>(r)][beta][gamma];
                        }
                    }
                }
            }
            const double gyro_pref = mu0_ms / gamma0_qp;

            for (int i = 0; i < nd_m; ++i) {
                const int qi_node = q_red_nodes[static_cast<size_t>(i)];
                if (qi_node < 0) continue;
                const uint32_t pvi = parent_verts[static_cast<size_t>(i)];
                const NodalTangentFrame &fi = out_pencil.tangent_frames[pvi];
                const Vec3 e_i[2] = {fi.e1, fi.e2};
                const double si = shape_m(i);

                if (need_stress && (mat.mel_kind != MagnetostrictionKind::None || has_shape_rot)) {
                    constexpr int row[6] = {0, 1, 2, 1, 0, 0}, col[6] = {0, 1, 2, 2, 2, 1};
                    for (int p = 0; p < 6; ++p) {
                        for (int a = 0; a < 2; ++a) {
                            double value = 0.0;
                            for (int r = 0; r < 3; ++r) {
                                const auto &ds = d_sigma_dm[r];
                                value += e_i[a][r] * 0.5 * (ds[row[p]][col[p]] + ds[col[p]][row[p]]);
                            }
                            int_magnetic_stress[static_cast<size_t>(i)][p][a] += w * si * value;
                        }
                    }
                }
                for (int j = 0; j < nd_m; ++j) {
                    const int qj_node = q_red_nodes[static_cast<size_t>(j)];
                    if (qj_node < 0) continue;
                    const uint32_t pvj = parent_verts[static_cast<size_t>(j)];
                    const NodalTangentFrame &fj = out_pencil.tangent_frames[pvj];
                    const Vec3 e_j[2] = {fj.e1, fj.e2};
                    const double sj = shape_m(j);

                    // Shifted exchange inner product: (D_k N_i)^* . (D_k N_j) on P1 magnetic space
                    Complex grad_dot{0.0, 0.0};
                    for (int d = 0; d < 3; ++d) {
                        grad_dot += std::conj(dk_phi_m[static_cast<size_t>(i)][static_cast<size_t>(d)]) *
                                    dk_phi_m[static_cast<size_t>(j)][static_cast<size_t>(d)];
                    }
                    const double mass_ij = w * si * sj;

                    for (int a = 0; a < 2; ++a) {
                        const int row_q = 2 * qi_node + a;
                        const Vec3 he_a = mat3_vec(local_stiff_3x3, e_i[a]);
                        for (int b = 0; b < 2; ++b) {
                            const int col_q = 2 * qj_node + b;
                            const double e_dot = dot3(e_i[a], e_j[b]);

                            Complex a_val = (2.0 * aex_qp * w * e_dot) * grad_dot +
                                            Complex(mass_ij * dot3(he_a, e_j[b]), 0.0);
                            b_Aqq.add(row_q, col_q, a_val);

                            const double g_proj = dot3(e_i[a], cross3(m0_qp, e_j[b]));
                            b_Gqq.add(row_q, col_q, {gyro_pref * mass_ij * g_proj, 0.0});

                            const double mg_val = gyro_pref * mass_ij * e_dot;
                            b_MGqq.add(row_q, col_q, {mg_val, 0.0});
                            if (alpha_qp > 0.0) {
                                b_Dqq.add(row_q, col_q, {alpha_qp * mg_val, 0.0});
                            }
                        }
                    }
                }

                // ------------------------------------------------------------
                // 3c. Cross-coupling A_qu(k): P1 magnetic row i, P1/P2 displacement col j
                // ------------------------------------------------------------
                for (int j = 0; j < nd_u; ++j) {
                    const auto &gk_j = dk_phi_u[static_cast<size_t>(j)];
                    for (int a = 0; a < 2; ++a) {
                        const int row_q = 2 * qi_node + a;
                        for (int beta = 0; beta < 3; ++beta) {
                            const int col_u = u_free_idx[static_cast<size_t>(j)][static_cast<size_t>(beta)];
                            if (col_u < 0) continue;
                            Complex sum{0.0, 0.0};
                            for (int r = 0; r < 3; ++r) {
                                const double ear = e_i[a][static_cast<size_t>(r)];
                                if (ear == 0.0) continue;
                                Complex inner{0.0, 0.0};
                                for (int gamma = 0; gamma < 3; ++gamma) {
                                    inner += d_sigma_dm[static_cast<size_t>(r)][beta][gamma] *
                                             gk_j[static_cast<size_t>(gamma)];
                                }
                                sum += ear * inner;
                            }
                            b_Aqu.add(row_q, col_u, (w * si) * sum);
                        }
                    }
                }

                // ------------------------------------------------------------
                // 3d. Barnett rotational Gilbert cross-damping D_qu^Barnett(k)
                // ------------------------------------------------------------
                if (has_barnett) {
                    for (int j = 0; j < nd_u; ++j) {
                        const auto &g = dk_phi_u[static_cast<size_t>(j)];
                        constexpr Complex z{0.0, 0.0};
                        const std::array<std::array<Complex, 3>, 3> Rj{{
                            {z, -0.5 * g[2], +0.5 * g[1]},
                            {+0.5 * g[2], z, -0.5 * g[0]},
                            {-0.5 * g[1], +0.5 * g[0], z},
                        }};
                        const auto Cj = build_m0_cross_R(Rj);
                        for (int a = 0; a < 2; ++a) {
                            const int row_q = 2 * qi_node + a;
                            for (int cb = 0; cb < 3; ++cb) {
                                const int col_u = u_free_idx[static_cast<size_t>(j)][static_cast<size_t>(cb)];
                                if (col_u < 0) continue;
                                Complex sum{0.0, 0.0};
                                for (int p = 0; p < 3; ++p) {
                                    sum += e_i[a][static_cast<size_t>(p)] * Cj[p][cb];
                                }
                                b_Dqu.add(row_q, col_u, (w * c_rot_barnett * si) * sum);
                            }
                        }
                    }
                }
            }
        }
        if (fields) {
            if (!(element_volume > 0.0) || !std::isfinite(element_volume)) {
                error = "FEM harmonic element has invalid integrated volume at submesh element " + std::to_string(e);
                return false;
            }
            for (int a = 0; a < nd_u; ++a) {
                for (int p = 0; p < 6; ++p) {
                    const int row = 6 * e + p;
                    for (int c = 0; c < 3; ++c)
                        b_strain.add(row, u_free_idx[static_cast<size_t>(a)][static_cast<size_t>(c)],
                                     int_strain[static_cast<size_t>(a)][p][c] / element_volume);
                }
            }
            if (need_stress) {
                for (int a = 0; a < nd_m; ++a) {
                    if (q_red_nodes[static_cast<size_t>(a)] >= 0) {
                        for (int p = 0; p < 6; ++p) {
                            const int row = 6 * e + p;
                            for (int t = 0; t < 2; ++t) {
                                b_sigma.add(row, 2 * q_red_nodes[static_cast<size_t>(a)] + t,
                                            {int_magnetic_stress[static_cast<size_t>(a)][p][t] / element_volume, 0.0});
                            }
                        }
                    }
                    if (use_th && p_free_idx[static_cast<size_t>(a)] >= 0) {
                        b_press.add(e, p_free_idx[static_cast<size_t>(a)],
                                    {int_pressure[static_cast<size_t>(a)] / element_volume, 0.0});
                    }
                }
            }
        }
    }

    // 3e. Schoenberg linear-slip cohesive interface assembly into K_uu and D_uu (exact for P1 and P2!)
    //     int_{Gamma_if} [[v]]^H . (K_if + i*omega*D_if) [[u]] dS, with [[u]] = u_B - u_A.
    if (!mech_space.schoenberg_split_facets.empty()) {
        mfem::Array<int> bdofs_a, bdofs_b;
        mfem::Vector shape_a, shape_b, xa(3), xb(3);
        for (const auto &sf : mech_space.schoenberg_split_facets) {
            if (sf.interface_index >= mech_space.schoenberg_interfaces.size()) {
                error = "assemble_coupled_magnon_polaron_3d: invalid Schoenberg interface index";
                return false;
            }
            const auto &spec = mech_space.schoenberg_interfaces[sf.interface_index];
            const bool add_d_if = opts.include_damping && spec.has_damping;
            if (add_d_if) {
                any_damping = true;
            }

            const mfem::FiniteElement *bfe_a = sub_u_scalar_fes.GetBE(sf.bdr_elem_a);
            const mfem::FiniteElement *bfe_b = sub_u_scalar_fes.GetBE(sf.bdr_elem_b);
            sub_u_scalar_fes.GetBdrElementDofs(sf.bdr_elem_a, bdofs_a);
            sub_u_scalar_fes.GetBdrElementDofs(sf.bdr_elem_b, bdofs_b);
            const int nda = bdofs_a.Size();
            const int ndb = bdofs_b.Size();
            shape_a.SetSize(nda);
            shape_b.SetSize(ndb);

            const int q_ord = 2 * std::max(bfe_a->GetOrder(), bfe_b->GetOrder());
            const mfem::IntegrationRule &bir = mfem::IntRules.Get(bfe_a->GetGeomType(), q_ord);
            const double geom_tol = std::max(1e-9 * std::sqrt(std::max(sf.area_m2, 1e-30)), 1e-15);

            for (int q = 0; q < bir.GetNPoints(); ++q) {
                const mfem::IntegrationPoint &ip_a = bir.IntPoint(q);
                mfem::IntegrationPoint ip_b;
                if (!MechanicalSubMeshSpace::map_schoenberg_facet_ip(sf, ip_a, ip_b)) {
                    error = "assemble_coupled_magnon_polaron_3d: failed mapping Schoenberg interface ip";
                    return false;
                }
                // Fetch bdr transforms sequentially: MFEM reuses a single internal BdrTransformation buffer!
                mfem::ElementTransformation *btr_a = sub_u_scalar_fes.GetBdrElementTransformation(sf.bdr_elem_a);
                btr_a->SetIntPoint(&ip_a);
                btr_a->Transform(ip_a, xa);
                const double ws = ip_a.weight * btr_a->Weight();
                mfem::ElementTransformation *btr_b = sub_u_scalar_fes.GetBdrElementTransformation(sf.bdr_elem_b);
                btr_b->SetIntPoint(&ip_b);
                btr_b->Transform(ip_b, xb);
                const double dx = xa(0) - xb(0), dy = xa(1) - xb(1), dz = xa(2) - xb(2);
                if (std::sqrt(dx * dx + dy * dy + dz * dz) > geom_tol) {
                    error = "assemble_coupled_magnon_polaron_3d: Schoenberg split facet physical mismatch";
                    return false;
                }
                bfe_a->CalcShape(ip_a, shape_a);
                bfe_b->CalcShape(ip_b, shape_b);

                auto emit_pair = [&](int sd_row, double sr, int sd_col, double sc, double sign) {
                    const double factor = sign * ws * sr * sc;
                    for (int ci = 0; ci < 3; ++ci) {
                        const int ru = out_pencil.full_u_dof_to_free[static_cast<size_t>(3 * sd_row + ci)];
                        if (ru < 0) continue;
                        for (int cj = 0; cj < 3; ++cj) {
                            const int cu = out_pencil.full_u_dof_to_free[static_cast<size_t>(3 * sd_col + cj)];
                            if (cu < 0) continue;
                            b_Kuu.add(ru, cu, {factor * spec.k_lab_pa_per_m[ci][cj], 0.0});
                            if (add_d_if) {
                                b_Duu.add(ru, cu, {factor * spec.d_lab_pa_s_per_m[ci][cj], 0.0});
                            }
                        }
                    }
                };

                for (int i = 0; i < nda; ++i) {
                    const int sda = (bdofs_a[i] >= 0) ? bdofs_a[i] : (-1 - bdofs_a[i]);
                    for (int j = 0; j < nda; ++j) {
                        const int sda2 = (bdofs_a[j] >= 0) ? bdofs_a[j] : (-1 - bdofs_a[j]);
                        emit_pair(sda, shape_a(i), sda2, shape_a(j), +1.0);
                    }
                    for (int j = 0; j < ndb; ++j) {
                        const int sdb = (bdofs_b[j] >= 0) ? bdofs_b[j] : (-1 - bdofs_b[j]);
                        emit_pair(sda, shape_a(i), sdb, shape_b(j), -1.0);
                    }
                }
                for (int i = 0; i < ndb; ++i) {
                    const int sdb = (bdofs_b[i] >= 0) ? bdofs_b[i] : (-1 - bdofs_b[i]);
                    for (int j = 0; j < nda; ++j) {
                        const int sda = (bdofs_a[j] >= 0) ? bdofs_a[j] : (-1 - bdofs_a[j]);
                        emit_pair(sdb, shape_b(i), sda, shape_a(j), -1.0);
                    }
                    for (int j = 0; j < ndb; ++j) {
                        const int sdb2 = (bdofs_b[j] >= 0) ? bdofs_b[j] : (-1 - bdofs_b[j]);
                        emit_pair(sdb, shape_b(i), sdb2, shape_b(j), +1.0);
                    }
                }
            }
        }
    }

    // 4. Assemble dynamic magnetostatics P_phi(k) & A_phiq(k) on Omega_universe (if demag enabled)
    if (opts.include_demag && n_phi_free > 0) {
        mfem::FiniteElementSpace parent_scalar_fespace(
            const_cast<mfem::Mesh *>(&parent_mesh), &p1_fec, 1);

        for (int pe = 0; pe < parent_mesh.GetNE(); ++pe) {
            mfem::ElementTransformation *tr = parent_scalar_fespace.GetElementTransformation(pe);
            const mfem::FiniteElement *fe = parent_scalar_fespace.GetFE(pe);
            mfem::Array<int> edofs;
            parent_scalar_fespace.GetElementDofs(pe, edofs);
            const int nd = edofs.Size();
            const bool is_fm = (pe < static_cast<int>(parent_elem_is_fm.size())) &&
                               (parent_elem_is_fm[static_cast<size_t>(pe)] != 0u);

            const ElasticRegionMaterial *fm_mat = nullptr;
            if (is_fm) {
                const uint32_t marker = static_cast<uint32_t>(parent_mesh.GetAttribute(pe));
                auto it = mat_by_marker.find(marker);
                if (it != mat_by_marker.end()) {
                    fm_mat = it->second;
                }
            }

            const int q_order = std::max(2 * fe->GetOrder() + 1, 2);
            const mfem::IntegrationRule &ir = mfem::IntRules.Get(fe->GetGeomType(), q_order);
            mfem::Vector shape(nd);
            mfem::DenseMatrix dshape_ref(nd, 3);
            mfem::DenseMatrix dshape_phys(nd, 3);

            for (int q = 0; q < ir.GetNPoints(); ++q) {
                const mfem::IntegrationPoint &ip = ir.IntPoint(q);
                tr->SetIntPoint(&ip);
                const double w = ip.weight * tr->Weight();
                if (w <= 0.0) continue;

                fe->CalcShape(ip, shape);
                fe->CalcDShape(ip, dshape_ref);
                mfem::Mult(dshape_ref, tr->InverseJacobian(), dshape_phys);

                std::vector<std::array<Complex, 3>> dk_w(static_cast<size_t>(nd));
                for (int a = 0; a < nd; ++a) {
                    const double sa = shape(a);
                    for (int d = 0; d < 3; ++d) {
                        dk_w[static_cast<size_t>(a)][static_cast<size_t>(d)] =
                            Complex(dshape_phys(a, d), -kvec[static_cast<size_t>(d)] * sa);
                    }
                }

                // P(k)_{ij} = int (D_k w_i)^* . (D_k w_j) dV
                for (int i = 0; i < nd; ++i) {
                    const int pi = parent_to_phi_free[static_cast<size_t>(edofs[i])];
                    if (pi < 0) continue;
                    for (int j = 0; j < nd; ++j) {
                        const int pj = parent_to_phi_free[static_cast<size_t>(edofs[j])];
                        if (pj < 0) continue;
                        Complex dot{0.0, 0.0};
                        for (int d = 0; d < 3; ++d) {
                            dot += std::conj(dk_w[static_cast<size_t>(i)][static_cast<size_t>(d)]) *
                                   dk_w[static_cast<size_t>(j)][static_cast<size_t>(d)];
                        }
                        b_Pphi.add(pi, pj, w * dot);
                    }

                    // A_phiq(k)_{i,(j,b)} = -int_{FM} (D_k w_i)^* . (Ms N_j e_{b,j}) dV
                    if (is_fm) {
                        double ms_qp = (fm_mat != nullptr) ? fm_mat->ms_a_m : ms_ref;
                        if (!opts.nodal_ms.empty()) {
                            ms_qp = 0.0;
                            for (int a = 0; a < nd; ++a) {
                                const uint32_t pv = static_cast<uint32_t>(edofs[a]);
                                if (pv < opts.nodal_ms.size()) ms_qp += shape(a) * opts.nodal_ms[pv];
                            }
                        }
                        for (int j = 0; j < nd; ++j) {
                            const uint32_t pvj = static_cast<uint32_t>(edofs[j]);
                            const int qj = out_pencil.full_fm_node_to_reduced[pvj];
                            if (qj < 0) continue;
                            const NodalTangentFrame &fj = out_pencil.tangent_frames[pvj];
                            const Vec3 e_j[2] = {fj.e1, fj.e2};
                            const double sj = shape(j);
                            for (int b = 0; b < 2; ++b) {
                                Complex dot{0.0, 0.0};
                                for (int d = 0; d < 3; ++d) {
                                    dot += std::conj(dk_w[static_cast<size_t>(i)][static_cast<size_t>(d)]) *
                                           e_j[b][static_cast<size_t>(d)];
                                }
                                b_Aphiq.add(pi, 2 * qj + b, (-w * ms_qp * sj) * dot);
                            }
                        }
                    }
                }
            }
        }

        // Optional Robin DtN boundary term on matched outer airbox faces (box OR sphere):
        //   int_Gamma beta w_i^* w_j dS
        if (opts.airbox_robin_beta > 0.0 && !opts.airbox_dirichlet_outer &&
            !airbox_outer_bdr_elems.empty()) {
            for (int be : airbox_outer_bdr_elems) {
                mfem::ElementTransformation *btr = parent_scalar_fespace.GetBdrElementTransformation(be);
                const mfem::FiniteElement *bfe = parent_scalar_fespace.GetBE(be);
                mfem::Array<int> bdofs;
                parent_scalar_fespace.GetBdrElementDofs(be, bdofs);
                const int bnd = bdofs.Size();
                const mfem::IntegrationRule &bir = mfem::IntRules.Get(bfe->GetGeomType(), 2 * bfe->GetOrder() + 1);
                mfem::Vector bshape(bnd);
                for (int q = 0; q < bir.GetNPoints(); ++q) {
                    const mfem::IntegrationPoint &ip = bir.IntPoint(q);
                    btr->SetIntPoint(&ip);
                    const double ws = ip.weight * btr->Weight() * opts.airbox_robin_beta;
                    bfe->CalcShape(ip, bshape);
                    for (int i = 0; i < bnd; ++i) {
                        const int pi = parent_to_phi_free[static_cast<size_t>(bdofs[i])];
                        if (pi < 0) continue;
                        for (int j = 0; j < bnd; ++j) {
                            const int pj = parent_to_phi_free[static_cast<size_t>(bdofs[j])];
                            if (pj < 0) continue;
                            b_Pphi.add(pi, pj, {ws * bshape(i) * bshape(j), 0.0});
                        }
                    }
                }
            }
        }
    }

    // 4b. Assemble quasi-electrostatic piezoelectric blocks K_{u,phi_e}(k), K_{phi_e,phi_e}(k),
    //     condensed floating electrodes, Dirichlet/IDT harmonic phasor lifting, and piezo stress!
    out_pencil.has_piezo = false;
    out_pencil.n_phi_demag = n_phi_free;
    out_pencil.n_phi_e = 0;
    out_pencil.piezo_gauge_pin_applied = false;
    out_pencil.mech_vertex_to_piezo_free.assign(static_cast<size_t>(n_mech_nodes), -1);
    out_pencil.mech_vertex_phi_e_dirichlet.assign(static_cast<size_t>(n_mech_nodes), {0.0, 0.0});
    out_pencil.piezo_dirichlet_lift_f_u.assign(static_cast<size_t>(n_u_free), {0.0, 0.0});
    out_pencil.piezo_dirichlet_lift_f_phi_e.clear();

    if (opts.piezo_ext != nullptr) {
        uint32_t piezo_order = 1u;
        uint32_t piezo_solver_pol = 0u;
        double piezo_rtol = 1.0e-12;
        double piezo_atol = 1.0e-18;
        std::vector<PiezoRegionMaterial> piezo_regions;
        std::vector<PiezoElectricBcRuntimeSpec> piezo_bcs;
        if (!parse_piezo_ext_abi(
                *opts.piezo_ext, piezo_order, piezo_solver_pol, piezo_rtol, piezo_atol,
                piezo_regions, piezo_bcs, error)) {
            return false;
        }
        if (piezo_order != 1u) {
            error = "assemble_coupled_magnon_polaron_3d: coupled spectral solver currently supports "
                    "potential_order == 1 (got " + std::to_string(piezo_order) + ")";
            return false;
        }

        std::unordered_map<uint32_t, const PiezoRegionMaterial *> piezo_by_marker;
        for (const auto &pr : piezo_regions) {
            if (pr.piezo_active) {
                piezo_by_marker[pr.cell_marker] = &pr;
            }
        }

        const int n_sub_elems = submesh.GetNE();
        std::vector<const PiezoRegionMaterial *> elem_piezo_mat(static_cast<size_t>(n_sub_elems), nullptr);
        std::vector<uint8_t> mech_v_is_piezo(static_cast<size_t>(n_mech_nodes), 0u);
        bool any_piezo_elem = false;

        Vec3 mech_bmin{1e300, 1e300, 1e300};
        Vec3 mech_bmax{-1e300, -1e300, -1e300};
        Vec3 piezo_bmin{1e300, 1e300, 1e300};
        Vec3 piezo_bmax{-1e300, -1e300, -1e300};
        std::unordered_map<uint32_t, std::pair<Vec3, Vec3>> region_bbox;

        for (uint32_t mv = 0; mv < n_mech_nodes; ++mv) {
            const double *v = submesh.GetVertex(static_cast<int>(mv));
            for (int d = 0; d < 3; ++d) {
                mech_bmin[d] = std::min(mech_bmin[d], v[d]);
                mech_bmax[d] = std::max(mech_bmax[d], v[d]);
            }
        }
        for (int e = 0; e < n_sub_elems; ++e) {
            const uint32_t marker = static_cast<uint32_t>(submesh.GetAttribute(e));
            auto pit = piezo_by_marker.find(marker);
            if (pit == piezo_by_marker.end()) continue;
            elem_piezo_mat[static_cast<size_t>(e)] = pit->second;
            any_piezo_elem = true;

            mfem::Array<int> ev;
            submesh.GetElementVertices(e, ev);
            auto rbit = region_bbox.find(marker);
            if (rbit == region_bbox.end()) {
                rbit = region_bbox.emplace(marker, std::make_pair(
                    Vec3{1e300, 1e300, 1e300}, Vec3{-1e300, -1e300, -1e300})).first;
            }
            for (int a = 0; a < ev.Size(); ++a) {
                const int mv = ev[a];
                mech_v_is_piezo[static_cast<size_t>(mv)] = 1u;
                const double *v = submesh.GetVertex(mv);
                for (int d = 0; d < 3; ++d) {
                    piezo_bmin[d] = std::min(piezo_bmin[d], v[d]);
                    piezo_bmax[d] = std::max(piezo_bmax[d], v[d]);
                    rbit->second.first[d] = std::min(rbit->second.first[d], v[d]);
                    rbit->second.second[d] = std::max(rbit->second.second[d], v[d]);
                }
            }
        }

        if (any_piezo_elem) {
            out_pencil.has_piezo = true;

            // Collect piezo boundary facets (exterior submesh boundaries + interior piezo/non-piezo interfaces)
            struct SpectralPiezoFacet {
                uint32_t region_marker = 0u;
                int bdr_attr = 0;
                Vec3 outward_normal{0.0, 0.0, 1.0};
                std::array<bool, 6> piezo_face{{false, false, false, false, false, false}};
                std::array<bool, 6> mech_face{{false, false, false, false, false, false}};
                std::array<bool, 6> region_face{{false, false, false, false, false, false}};
                std::vector<int> mech_verts;
            };
            auto elem_centroid = [&](int e) -> Vec3 {
                mfem::Array<int> ev;
                submesh.GetElementVertices(e, ev);
                Vec3 c{0.0, 0.0, 0.0};
                for (int a = 0; a < ev.Size(); ++a) {
                    const double *v = submesh.GetVertex(ev[a]);
                    c[0] += v[0]; c[1] += v[1]; c[2] += v[2];
                }
                const double inv = 1.0 / static_cast<double>(std::max(1, ev.Size()));
                return {c[0] * inv, c[1] * inv, c[2] * inv};
            };
            auto box_mask = [](const std::vector<Vec3> &pts, const Vec3 &bmin, const Vec3 &bmax) {
                std::array<bool, 6> mask{{false, false, false, false, false, false}};
                if (pts.empty()) return mask;
                const double span = std::max({bmax[0] - bmin[0], bmax[1] - bmin[1], bmax[2] - bmin[2], 1.0e-12});
                const double tol = 1.0e-6 * span;
                for (int d = 0; d < 3; ++d) {
                    bool all_min = true, all_max = true;
                    for (const auto &p : pts) {
                        if (std::abs(p[d] - bmin[d]) > tol) all_min = false;
                        if (std::abs(p[d] - bmax[d]) > tol) all_max = false;
                    }
                    mask[2 * d + 0] = all_min;
                    mask[2 * d + 1] = all_max;
                }
                return mask;
            };

            std::vector<SpectralPiezoFacet> facets;
            std::unordered_map<int, int> face_to_bdr_elem;
            for (int be = 0; be < submesh.GetNBE(); ++be) {
                const int fidx = submesh.GetBdrElementFaceIndex(be);
                if (fidx >= 0) face_to_bdr_elem[fidx] = be;
            }
            const int n_faces = submesh.GetNumFaces();
            for (int f = 0; f < n_faces; ++f) {
                int e1 = -1, e2 = -1;
                submesh.GetFaceElements(f, &e1, &e2);
                const bool p1 = (e1 >= 0 && e1 < n_sub_elems && elem_piezo_mat[static_cast<size_t>(e1)] != nullptr);
                const bool p2 = (e2 >= 0 && e2 < n_sub_elems && elem_piezo_mat[static_cast<size_t>(e2)] != nullptr);
                if (p1 == p2) continue;
                const int pe = p1 ? e1 : e2;
                SpectralPiezoFacet rec{};
                rec.region_marker = static_cast<uint32_t>(submesh.GetAttribute(pe));
                auto bfit = face_to_bdr_elem.find(f);
                if (bfit != face_to_bdr_elem.end()) {
                    rec.bdr_attr = submesh.GetBdrAttribute(bfit->second);
                }
                mfem::Array<int> fverts;
                submesh.GetFaceVertices(f, fverts);
                std::vector<Vec3> fpts;
                fpts.reserve(static_cast<size_t>(fverts.Size()));
                Vec3 fcent{0.0, 0.0, 0.0};
                for (int a = 0; a < fverts.Size(); ++a) {
                    const int mv = fverts[a];
                    rec.mech_verts.push_back(mv);
                    const double *v = submesh.GetVertex(mv);
                    fpts.push_back({v[0], v[1], v[2]});
                    fcent[0] += v[0]; fcent[1] += v[1]; fcent[2] += v[2];
                }
                if (!fpts.empty()) {
                    const double inv = 1.0 / static_cast<double>(fpts.size());
                    fcent[0] *= inv; fcent[1] *= inv; fcent[2] *= inv;
                }
                if (fpts.size() >= 3u) {
                    const Vec3 u1{fpts[1][0] - fpts[0][0], fpts[1][1] - fpts[0][1], fpts[1][2] - fpts[0][2]};
                    const Vec3 u2{fpts[2][0] - fpts[0][0], fpts[2][1] - fpts[0][1], fpts[2][2] - fpts[0][2]};
                    Vec3 nrm = normalize3(cross3(u1, u2));
                    const Vec3 ec = elem_centroid(pe);
                    const Vec3 out_dir{fcent[0] - ec[0], fcent[1] - ec[1], fcent[2] - ec[2]};
                    if (dot3(nrm, out_dir) < 0.0) {
                        nrm = {-nrm[0], -nrm[1], -nrm[2]};
                    }
                    rec.outward_normal = nrm;
                }
                rec.piezo_face = box_mask(fpts, piezo_bmin, piezo_bmax);
                rec.mech_face = box_mask(fpts, mech_bmin, mech_bmax);
                auto rbit = region_bbox.find(rec.region_marker);
                if (rbit != region_bbox.end()) {
                    rec.region_face = box_mask(fpts, rbit->second.first, rbit->second.second);
                }
                facets.push_back(std::move(rec));
            }

            // Classify piezo periodic classes into Dirichlet/Grounded/IDT, FloatingElectrode, or Free
            std::vector<uint8_t> pcls_is_piezo(static_cast<size_t>(n_parent_periodic), 0u);
            for (uint32_t mv = 0; mv < n_mech_nodes; ++mv) {
                if (!mech_v_is_piezo[mv]) continue;
                const uint32_t pv = mech_space.mech_vertex_to_parent[mv];
                pcls_is_piezo[static_cast<size_t>(parent_periodic_class[pv])] = 1u;
            }

            std::vector<uint8_t> pcls_dirichlet(static_cast<size_t>(n_parent_periodic), 0u);
            std::vector<Complex> pcls_dir_phasor(static_cast<size_t>(n_parent_periodic), {0.0, 0.0});
            std::vector<int> pcls_floating_elec(static_cast<size_t>(n_parent_periodic), -1);

            for (const auto &bc : piezo_bcs) {
                if (bc.kind == FULLMAG_FEM_ELECTRIC_BC_OPEN_CIRCUIT) continue;
                const Complex bc_phasor = bc.evaluate_harmonic_phasor();
                for (const auto &fac : facets) {
                    if (bc.region_marker != 0u && fac.region_marker != bc.region_marker) continue;
                    bool matched = false;
                    if (bc.facet_marker != 0u) {
                        matched = (fac.bdr_attr == static_cast<int>(bc.facet_marker));
                    } else if ((bc.face_mask & (1u << 6u)) != 0u) {
                        matched = true;
                    } else if (bc.face_mask != 0u) {
                        const auto &fmask = (bc.region_marker != 0u) ? fac.region_face : fac.piezo_face;
                        for (int bit = 0; bit < 6; ++bit) {
                            if ((bc.face_mask & (1u << static_cast<uint32_t>(bit))) != 0u &&
                                (fmask[static_cast<size_t>(bit)] ||
                                 (bc.region_marker == 0u && fac.mech_face[static_cast<size_t>(bit)]))) {
                                matched = true;
                                break;
                            }
                        }
                    }
                    if (!matched) continue;

                    for (int mv : fac.mech_verts) {
                        const uint32_t pv = mech_space.mech_vertex_to_parent[static_cast<size_t>(mv)];
                        const int pcls = parent_periodic_class[pv];
                        if (bc.kind == FULLMAG_FEM_ELECTRIC_BC_GROUNDED ||
                            bc.kind == FULLMAG_FEM_ELECTRIC_BC_DIRICHLET_POTENTIAL) {
                            const Complex v_new = (bc.kind == FULLMAG_FEM_ELECTRIC_BC_GROUNDED)
                                ? Complex{0.0, 0.0}
                                : bc_phasor;
                            if (pcls_dirichlet[static_cast<size_t>(pcls)] != 0u) {
                                const double diff = std::abs(pcls_dir_phasor[static_cast<size_t>(pcls)] - v_new);
                                const double scale = std::max({1.0, std::abs(v_new),
                                    std::abs(pcls_dir_phasor[static_cast<size_t>(pcls)])});
                                if (diff > 1.0e-12 * scale) {
                                    error = "assemble_coupled_magnon_polaron_3d: conflicting Dirichlet/Grounded "
                                            "electric potentials on shared vertex/periodic class";
                                    return false;
                                }
                            }
                            pcls_dirichlet[static_cast<size_t>(pcls)] = 1u;
                            pcls_dir_phasor[static_cast<size_t>(pcls)] = v_new;
                        } else if (bc.kind == FULLMAG_FEM_ELECTRIC_BC_IDT_VOLTAGE) {
                            const double *vc = submesh.GetVertex(mv);
                            double weight = 0.0;
                            if (!evaluate_idt_finger_polarity(
                                    bc, Vec3{vc[0], vc[1], vc[2]}, fac.outward_normal, weight)) {
                                continue; // inter-finger gap: natural D_n = 0
                            }
                            const Complex v_new = bc_phasor * weight;
                            if (pcls_dirichlet[static_cast<size_t>(pcls)] != 0u) {
                                const double diff = std::abs(pcls_dir_phasor[static_cast<size_t>(pcls)] - v_new);
                                const double scale = std::max({1.0, std::abs(v_new),
                                    std::abs(pcls_dir_phasor[static_cast<size_t>(pcls)])});
                                if (diff > 1.0e-12 * scale) {
                                    error = "assemble_coupled_magnon_polaron_3d: conflicting IDT finger "
                                            "voltage phasor on shared vertex/periodic class";
                                    return false;
                                }
                            }
                            pcls_dirichlet[static_cast<size_t>(pcls)] = 1u;
                            pcls_dir_phasor[static_cast<size_t>(pcls)] = v_new;
                        } else if (bc.kind == FULLMAG_FEM_ELECTRIC_BC_FLOATING_ELECTRODE) {
                            const int eidx = static_cast<int>(bc.electrode_index);
                            if (pcls_floating_elec[static_cast<size_t>(pcls)] >= 0 &&
                                pcls_floating_elec[static_cast<size_t>(pcls)] != eidx) {
                                error = "assemble_coupled_magnon_polaron_3d: overlapping distinct FloatingElectrode "
                                        "indices on shared piezo boundary vertex";
                                return false;
                            }
                            pcls_floating_elec[static_cast<size_t>(pcls)] = eidx;
                        }
                    }
                }
            }

            // Gauge pin unpinned piezo connected components ONLY at k == 0 (for k != 0, D_k is strictly SPD!)
            const double k_norm_sq_piezo =
                kvec[0] * kvec[0] + kvec[1] * kvec[1] + kvec[2] * kvec[2];
            if (k_norm_sq_piezo == 0.0) {
                std::vector<std::vector<int>> adj(static_cast<size_t>(n_parent_periodic));
                for (int e = 0; e < n_sub_elems; ++e) {
                    if (elem_piezo_mat[static_cast<size_t>(e)] == nullptr) continue;
                    mfem::Array<int> ev;
                    submesh.GetElementVertices(e, ev);
                    for (int i = 0; i < ev.Size(); ++i) {
                        const int ci = parent_periodic_class[mech_space.mech_vertex_to_parent[static_cast<size_t>(ev[i])]];
                        for (int j = i + 1; j < ev.Size(); ++j) {
                            const int cj = parent_periodic_class[mech_space.mech_vertex_to_parent[static_cast<size_t>(ev[j])]];
                            if (ci != cj) {
                                adj[static_cast<size_t>(ci)].push_back(cj);
                                adj[static_cast<size_t>(cj)].push_back(ci);
                            }
                        }
                    }
                }
                std::vector<uint8_t> visited(static_cast<size_t>(n_parent_periodic), 0u);
                for (int pcls = 0; pcls < n_parent_periodic; ++pcls) {
                    if (!pcls_is_piezo[static_cast<size_t>(pcls)] || visited[static_cast<size_t>(pcls)]) continue;
                    std::vector<int> comp;
                    std::queue<int> q;
                    q.push(pcls);
                    visited[static_cast<size_t>(pcls)] = 1u;
                    bool has_dir = false;
                    while (!q.empty()) {
                        const int cur = q.front();
                        q.pop();
                        comp.push_back(cur);
                        if (pcls_dirichlet[static_cast<size_t>(cur)]) has_dir = true;
                        for (int nb : adj[static_cast<size_t>(cur)]) {
                            if (!visited[static_cast<size_t>(nb)]) {
                                visited[static_cast<size_t>(nb)] = 1u;
                                q.push(nb);
                            }
                        }
                    }
                    if (!has_dir && !comp.empty()) {
                        int pin_cls = comp.front();
                        for (int c : comp) {
                            if (pcls_floating_elec[static_cast<size_t>(c)] < 0) {
                                pin_cls = c;
                                break;
                            }
                        }
                        pcls_dirichlet[static_cast<size_t>(pin_cls)] = 1u;
                        pcls_dir_phasor[static_cast<size_t>(pin_cls)] = {0.0, 0.0};
                        out_pencil.piezo_gauge_pin_applied = true;
                    }
                }
            }

            // Assign compact condensed piezo potential DOFs:
            //   1 master DOF per active non-Dirichlet floating electrode + 1 per free piezo periodic class
            std::unordered_map<int, int> float_elec_to_dof;
            std::vector<int> pcls_to_piezo_free(static_cast<size_t>(n_parent_periodic), -1);
            int n_phi_e_free = 0;
            for (int pcls = 0; pcls < n_parent_periodic; ++pcls) {
                if (!pcls_is_piezo[static_cast<size_t>(pcls)]) continue;
                if (pcls_dirichlet[static_cast<size_t>(pcls)]) continue;
                const int fe = pcls_floating_elec[static_cast<size_t>(pcls)];
                if (fe >= 0) {
                    auto it = float_elec_to_dof.find(fe);
                    if (it == float_elec_to_dof.end()) {
                        const int dof = n_phi_e_free++;
                        float_elec_to_dof.emplace(fe, dof);
                        pcls_to_piezo_free[static_cast<size_t>(pcls)] = dof;
                    } else {
                        pcls_to_piezo_free[static_cast<size_t>(pcls)] = it->second;
                    }
                } else {
                    pcls_to_piezo_free[static_cast<size_t>(pcls)] = n_phi_e_free++;
                }
            }

            for (uint32_t mv = 0; mv < n_mech_nodes; ++mv) {
                if (!mech_v_is_piezo[mv]) continue;
                const uint32_t pv = mech_space.mech_vertex_to_parent[mv];
                const int pcls = parent_periodic_class[pv];
                out_pencil.mech_vertex_to_piezo_free[mv] = pcls_to_piezo_free[static_cast<size_t>(pcls)];
                if (pcls_dirichlet[static_cast<size_t>(pcls)]) {
                    out_pencil.mech_vertex_phi_e_dirichlet[mv] = pcls_dir_phasor[static_cast<size_t>(pcls)];
                }
            }

            out_pencil.n_phi_e = n_phi_e_free;
            out_pencil.n_phi = n_phi_free + n_phi_e_free;
            out_pencil.piezo_dirichlet_lift_f_phi_e.assign(static_cast<size_t>(n_phi_e_free), {0.0, 0.0});

            ComplexCsrBuilder b_Auphi(n_u_free, n_phi_e_free);
            ComplexCsrBuilder b_Kphie(n_phi_e_free, n_phi_e_free);
            ComplexCsrBuilder b_sigma_piezo(
                (fields && need_stress) ? (6 * n_sub_elems) : 0, n_phi_e_free);
            if (fields && need_stress) {
                fields->piezo_stress_dirichlet.assign(static_cast<size_t>(6 * n_sub_elems), {0.0, 0.0});
            }

            mfem::FiniteElementSpace sub_phi_fespace(
                const_cast<mfem::Mesh *>(&submesh), &p1_fec, 1);

            for (int e = 0; e < n_sub_elems; ++e) {
                const PiezoRegionMaterial *pm = elem_piezo_mat[static_cast<size_t>(e)];
                if (pm == nullptr) continue;

                mfem::ElementTransformation *tr = sub_phi_fespace.GetElementTransformation(e);
                const mfem::FiniteElement *fe = sub_phi_fespace.GetFE(e);
                mfem::Array<int> edofs;
                sub_phi_fespace.GetElementDofs(e, edofs);
                const int nd = edofs.Size();

                std::vector<std::array<int, 3>> u_free_e(static_cast<size_t>(nd), {-1, -1, -1});
                std::vector<int> phi_free_e(static_cast<size_t>(nd), -1);
                std::vector<Complex> phi_dir_e(static_cast<size_t>(nd), {0.0, 0.0});
                bool elem_has_dir_phasor = false;
                for (int a = 0; a < nd; ++a) {
                    const int mv = edofs[a];
                    for (int c = 0; c < 3; ++c) {
                        u_free_e[static_cast<size_t>(a)][static_cast<size_t>(c)] =
                            out_pencil.full_u_dof_to_free[static_cast<size_t>(3 * mv + c)];
                    }
                    phi_free_e[static_cast<size_t>(a)] = out_pencil.mech_vertex_to_piezo_free[static_cast<size_t>(mv)];
                    phi_dir_e[static_cast<size_t>(a)] = out_pencil.mech_vertex_phi_e_dirichlet[static_cast<size_t>(mv)];
                    if (phi_dir_e[static_cast<size_t>(a)] != Complex{0.0, 0.0}) {
                        elem_has_dir_phasor = true;
                    }
                }

                const int q_order = std::max(2 * fe->GetOrder() + 1, 2);
                const mfem::IntegrationRule &ir = mfem::IntRules.Get(fe->GetGeomType(), q_order);
                mfem::Vector shape(nd);
                mfem::DenseMatrix dshape_ref(nd, 3);
                mfem::DenseMatrix dshape_phys(nd, 3);

                double elem_vol = 0.0;
                std::vector<std::array<Complex, 6>> int_sig_piezo_free;
                std::array<Complex, 6> int_sig_piezo_dir{};
                if (fields && need_stress) {
                    int_sig_piezo_free.assign(static_cast<size_t>(nd), {});
                }

                for (int q = 0; q < ir.GetNPoints(); ++q) {
                    const mfem::IntegrationPoint &ip = ir.IntPoint(q);
                    tr->SetIntPoint(&ip);
                    const double w = ip.weight * tr->Weight();
                    if (w <= 0.0) continue;
                    elem_vol += w;

                    fe->CalcShape(ip, shape);
                    fe->CalcDShape(ip, dshape_ref);
                    mfem::Mult(dshape_ref, tr->InverseJacobian(), dshape_phys);

                    std::vector<std::array<Complex, 3>> dk(static_cast<size_t>(nd));
                    for (int a = 0; a < nd; ++a) {
                        const double sa = shape(a);
                        for (int d = 0; d < 3; ++d) {
                            dk[static_cast<size_t>(a)][static_cast<size_t>(d)] =
                                Complex(dshape_phys(a, d), -kvec[static_cast<size_t>(d)] * sa);
                        }
                    }

                    // Precompute e^T * (D_k psi_b) [6] and eps^S * (D_k psi_b) [3] per local node b
                    std::vector<std::array<Complex, 6>> eT_dk(static_cast<size_t>(nd));
                    std::vector<std::array<Complex, 3>> eps_dk(static_cast<size_t>(nd));
                    for (int b = 0; b < nd; ++b) {
                        const auto &gb = dk[static_cast<size_t>(b)];
                        for (int m = 0; m < 6; ++m) {
                            eT_dk[static_cast<size_t>(b)][static_cast<size_t>(m)] =
                                pm->e_voigt_lab[0][m] * gb[0] +
                                pm->e_voigt_lab[1][m] * gb[1] +
                                pm->e_voigt_lab[2][m] * gb[2];
                        }
                        for (int d = 0; d < 3; ++d) {
                            eps_dk[static_cast<size_t>(b)][static_cast<size_t>(d)] =
                                pm->eps_s_lab[d][0] * gb[0] +
                                pm->eps_s_lab[d][1] * gb[1] +
                                pm->eps_s_lab[d][2] * gb[2];
                        }
                        if (fields && need_stress) {
                            for (int m = 0; m < 6; ++m) {
                                int_sig_piezo_free[static_cast<size_t>(b)][static_cast<size_t>(m)] +=
                                    w * eT_dk[static_cast<size_t>(b)][static_cast<size_t>(m)];
                            }
                        }
                    }

                    // 1. Assemble K_{phi_e, phi_e}(k)_{ab} = +int (D_k psi_a)^H eps^S (D_k psi_b) dV
                    for (int a = 0; a < nd; ++a) {
                        const int pa = phi_free_e[static_cast<size_t>(a)];
                        if (pa < 0) continue;
                        const auto &ga = dk[static_cast<size_t>(a)];
                        for (int b = 0; b < nd; ++b) {
                            const int pb = phi_free_e[static_cast<size_t>(b)];
                            if (pb < 0) continue;
                            const auto &eb = eps_dk[static_cast<size_t>(b)];
                            const Complex val =
                                std::conj(ga[0]) * eb[0] +
                                std::conj(ga[1]) * eb[1] +
                                std::conj(ga[2]) * eb[2];
                            b_Kphie.add(pa, pb, w * val);
                        }
                    }

                    // 2. Assemble K_{u, phi_e}(k)_{(a,c), b} = +int B_a(k)_{:,c}^H * (e^T D_k psi_b) dV
                    for (int a = 0; a < nd; ++a) {
                        const auto &ga = dk[static_cast<size_t>(a)];
                        const Complex gx_c = std::conj(ga[0]);
                        const Complex gy_c = std::conj(ga[1]);
                        const Complex gz_c = std::conj(ga[2]);
                        for (int b = 0; b < nd; ++b) {
                            const int pb = phi_free_e[static_cast<size_t>(b)];
                            if (pb < 0) continue;
                            const auto &s = eT_dk[static_cast<size_t>(b)];
                            const Complex f_c[3] = {
                                gx_c * s[0] + gz_c * s[4] + gy_c * s[5],
                                gy_c * s[1] + gz_c * s[3] + gx_c * s[5],
                                gz_c * s[2] + gy_c * s[3] + gx_c * s[4],
                            };
                            for (int c = 0; c < 3; ++c) {
                                const int uf = u_free_e[static_cast<size_t>(a)][static_cast<size_t>(c)];
                                if (uf >= 0) {
                                    b_Auphi.add(uf, pb, w * f_c[c]);
                                }
                            }
                        }
                    }

                    // 3. Dirichlet / IDT harmonic voltage phasor lifting:
                    //    f_u_lift    -= int B_u(k)^H e^T (D_k phi_D) dV
                    //    f_phi_e_lift += int (D_k psi)^H eps^S (D_k phi_D) dV
                    if (elem_has_dir_phasor) {
                        std::array<Complex, 3> dk_phi_D{{{0.0, 0.0}, {0.0, 0.0}, {0.0, 0.0}}};
                        for (int b = 0; b < nd; ++b) {
                            if (phi_dir_e[static_cast<size_t>(b)] == Complex{0.0, 0.0}) continue;
                            const Complex vd = phi_dir_e[static_cast<size_t>(b)];
                            for (int d = 0; d < 3; ++d) {
                                dk_phi_D[static_cast<size_t>(d)] += dk[static_cast<size_t>(b)][static_cast<size_t>(d)] * vd;
                            }
                        }
                        std::array<Complex, 6> s_D{};
                        for (int m = 0; m < 6; ++m) {
                            s_D[static_cast<size_t>(m)] =
                                pm->e_voigt_lab[0][m] * dk_phi_D[0] +
                                pm->e_voigt_lab[1][m] * dk_phi_D[1] +
                                pm->e_voigt_lab[2][m] * dk_phi_D[2];
                            if (fields && need_stress) {
                                int_sig_piezo_dir[static_cast<size_t>(m)] += w * s_D[static_cast<size_t>(m)];
                            }
                        }
                        std::array<Complex, 3> eps_D{};
                        for (int d = 0; d < 3; ++d) {
                            eps_D[static_cast<size_t>(d)] =
                                pm->eps_s_lab[d][0] * dk_phi_D[0] +
                                pm->eps_s_lab[d][1] * dk_phi_D[1] +
                                pm->eps_s_lab[d][2] * dk_phi_D[2];
                        }
                        for (int a = 0; a < nd; ++a) {
                            const auto &ga = dk[static_cast<size_t>(a)];
                            const Complex gx_c = std::conj(ga[0]);
                            const Complex gy_c = std::conj(ga[1]);
                            const Complex gz_c = std::conj(ga[2]);
                            const Complex f_c[3] = {
                                gx_c * s_D[0] + gz_c * s_D[4] + gy_c * s_D[5],
                                gy_c * s_D[1] + gz_c * s_D[3] + gx_c * s_D[5],
                                gz_c * s_D[2] + gy_c * s_D[3] + gx_c * s_D[4],
                            };
                            for (int c = 0; c < 3; ++c) {
                                const int uf = u_free_e[static_cast<size_t>(a)][static_cast<size_t>(c)];
                                if (uf >= 0) {
                                    out_pencil.piezo_dirichlet_lift_f_u[static_cast<size_t>(uf)] -= w * f_c[c];
                                }
                            }
                            const int pa = phi_free_e[static_cast<size_t>(a)];
                            if (pa >= 0) {
                                const Complex gp =
                                    gx_c * eps_D[0] + gy_c * eps_D[1] + gz_c * eps_D[2];
                                out_pencil.piezo_dirichlet_lift_f_phi_e[static_cast<size_t>(pa)] += w * gp;
                            }
                        }
                    }
                }

                if (fields && need_stress && elem_vol > 0.0) {
                    const double inv_v = 1.0 / elem_vol;
                    for (int b = 0; b < nd; ++b) {
                        const int pb = phi_free_e[static_cast<size_t>(b)];
                        if (pb < 0) continue;
                        for (int m = 0; m < 6; ++m) {
                            b_sigma_piezo.add(6 * e + m, pb,
                                inv_v * int_sig_piezo_free[static_cast<size_t>(b)][static_cast<size_t>(m)]);
                        }
                    }
                    if (elem_has_dir_phasor) {
                        for (int m = 0; m < 6; ++m) {
                            fields->piezo_stress_dirichlet[static_cast<size_t>(6 * e + m)] =
                                inv_v * int_sig_piezo_dir[static_cast<size_t>(m)];
                        }
                    }
                }
            }

            if (n_phi_e_free > 0) {
                out_pencil.A_uphi = b_Auphi.finalize(false);
                out_pencil.A_phiu = out_pencil.A_uphi.adjoint();
                out_pencil.K_phi_e = b_Kphie.finalize(true);
            }
            if (fields && need_stress) {
                fields->piezo_stress_phi_e = b_sigma_piezo.finalize(false);
            }
        }
    }

    // 5. Finalize all unscaled blocks and enforce exact adjoints A_uq = A_qu^H, B_up = B_pu^H, A_qphi = -mu0 * A_phiq^H
    if (fields) {
        fields->strain_u = b_strain.finalize(false);
        if (need_stress) {
            fields->magnetic_stress_q = b_sigma.finalize(false);
            if (use_th) {
                fields->pressure_p = b_press.finalize(false);
            }
        }
    }
    out_pencil.fm_volume_m3 = fm_volume;
    out_pencil.lossless = !any_damping;

    out_pencil.A_qq = b_Aqq.finalize(true);
    out_pencil.G_qq = b_Gqq.finalize(false);
    out_pencil.D_qq = b_Dqq.finalize(false);
    out_pencil.D_qu_barnett = b_Dqu.finalize(false);
    out_pencil.D_uq_barnett = out_pencil.D_qu_barnett.adjoint();
    out_pencil.M_G_qq = b_MGqq.finalize(true);
    out_pencil.A_qu = b_Aqu.finalize(false);
    out_pencil.A_uq = out_pencil.A_qu.adjoint();
    out_pencil.K_uu = b_Kuu.finalize(true);
    out_pencil.D_uu = b_Duu.finalize(false);
    out_pencil.M_uu = b_Muu.finalize(true);
    if (n_p_free > 0) {
        out_pencil.B_pu = b_Bpu.finalize(false);
        out_pencil.B_up = out_pencil.B_pu.adjoint();
        out_pencil.C_pp = b_Cpp.finalize(true);
    }
    if (n_phi_free > 0) {
        out_pencil.P_phi = b_Pphi.finalize(true);
        out_pencil.A_phiq = b_Aphiq.finalize(false);
        out_pencil.A_qphi = scale_csr(out_pencil.A_phiq.adjoint(), {-kMu0, 0.0});
    }

    double torque_square_weighted = 0.0;
    double relative_torque_square_weighted = 0.0;
    double torque_weight = 0.0;
    for (int qred = 0; qred < n_fm_red; ++qred) {
        const size_t qi = static_cast<size_t>(qred);
        const double mass = equilibrium_lumped_ms[qi];
        if (!std::isfinite(mass)) {
            error = "nonfinite magnetic equilibrium lumped Ms mass at reduced site " + std::to_string(qred);
            return false;
        }
        if (!(mass > 0.0)) continue;
        const double h1 = equilibrium_tangent_gradient[qi][0] / (kMu0 * mass);
        const double h2 = equilibrium_tangent_gradient[qi][1] / (kMu0 * mass);
        const double torque = std::hypot(h1, h2);
        const double field_scale = std::max(1.0, equilibrium_lumped_field_scale[qi] / mass);
        const double relative_torque = torque / field_scale;
        if (!std::isfinite(h1) || !std::isfinite(h2) || !std::isfinite(torque) ||
            !std::isfinite(field_scale) || !std::isfinite(relative_torque)) {
            error = "nonfinite magnetic equilibrium first variation at reduced site " + std::to_string(qred);
            return false;
        }
        out_pencil.equilibrium_max_torque_a_m = std::max(out_pencil.equilibrium_max_torque_a_m, torque);
        out_pencil.equilibrium_max_relative_torque =
            std::max(out_pencil.equilibrium_max_relative_torque, relative_torque);
        torque_square_weighted += mass * torque * torque;
        relative_torque_square_weighted += mass * relative_torque * relative_torque;
        torque_weight += mass;
    }
    if (torque_weight > 0.0) {
        out_pencil.equilibrium_rms_torque_a_m = std::sqrt(torque_square_weighted / torque_weight);
        out_pencil.equilibrium_rms_relative_torque =
            std::sqrt(relative_torque_square_weighted / torque_weight);
        out_pencil.equilibrium_torque_valid = true;
    }

    // 6. Mandatory congruent scaling (S_L^T, S, E_scale)
    out_pencil.build_congruent_scaling(opts.target_omega_rad_s);
    return true;
}

bool assemble_coupled_driven_rhs_3d(
    const MechanicalSubMeshSpace &mech_space,
    const CoupledMagnonPolaronPencil &pencil,
    const std::array<Complex, 3> &h_rf_a_m,
    const std::vector<fullmag_fem_acoustic_drive_desc_v1> &acoustic_drives,
    std::vector<Complex> &out_f_q,
    std::vector<Complex> &out_f_u,
    std::string &error,
    std::vector<Complex> *out_f_phi_opt)
{
    error.clear();
    out_f_q.assign(static_cast<size_t>(pencil.n_q), {0.0, 0.0});
    out_f_u.assign(static_cast<size_t>(pencil.n_u), {0.0, 0.0});
    if (out_f_phi_opt != nullptr) {
        out_f_phi_opt->assign(static_cast<size_t>(pencil.n_phi), {0.0, 0.0});
    }

    if (mech_space.submesh == nullptr) {
        error = "assemble_coupled_driven_rhs_3d: uninitialized submesh";
        return false;
    }
    const mfem::Mesh &submesh = *mech_space.submesh;
    const int u_ord = (pencil.u_fe_order >= 1 && pencil.u_fe_order <= 2) ? pencil.u_fe_order : 1;
    mfem::H1_FECollection u_fec(u_ord, 3);
    mfem::FiniteElementSpace sub_scalar_fespace(const_cast<mfem::Mesh *>(&submesh), &u_fec, 1);

    // 1. Magnetic RF drive: (f_q^drive)_{i,a} = int_{Omega_FM} mu0 * Ms * N_i * (e_{a,i} . h_rf) dV [J]
    for (int c = 0; c < 3; ++c) {
        if (h_rf_a_m[c] == Complex{} || pencil.n_q == 0) continue;
        const auto &load = pencil.uniform_rf.loads[c];
        if (load.size() != out_f_q.size()) {
            error = "uniform magnetic RF functionals were not assembled";
            return false;
        }
        for (size_t i = 0; i < load.size(); ++i) out_f_q[i] += load[i] * h_rf_a_m[c];
    }

    // 2. Mechanical harmonic acoustic drives:
    //    drive_kind == 3 (HarmonicSurfaceTraction):
    //      geometry_params[0..2] = Re(t_rf) [Pa], geometry_params[3..5] = Im(t_rf) [Pa]
    //    drive_kind == 1 (IdtSurfaceTraction):
    //      geometry_params[0..2] = traction amplitude [Pa]
    //      geometry_params[3..5] = k_idt [rad/m] = (2*pi/pitch) * dir_hat
    //      geometry_params[6]    = phase_rad [rad]
    //      geometry_params[7]    = aperture_m [m] (0 => full matched surface)
    //      waveform_params[0..2] = center_m [m]
    //      waveform_params[3]    = finger_pairs (0 => unwindowed)
    //      waveform_params[4]    = pitch_m [m]
    if (!acoustic_drives.empty() && pencil.n_u > 0) {
        for (const auto &drv : acoustic_drives) {
            if (drv.drive_kind != 3u && drv.drive_kind != 1u) {
                error = "assemble_coupled_driven_rhs_3d: unsupported frequency-domain acoustic drive_kind=" +
                        std::to_string(drv.drive_kind) +
                        " (only HarmonicSurfaceTraction=3 and IdtSurfaceTraction=1 are supported)";
                return false;
            }
            const uint32_t face_mask = drv.target_marker & 0x7fu;
            const uint32_t region_marker = (drv.target_marker >> 16u) & 0xffffu;
            const std::vector<int> matched_bdr_elems =
                mech_space.match_boundary_facets(face_mask, region_marker);

            // Precompute IDT direction unit vector and active half-extents if drive_kind == 1
            Vec3 k_idt{drv.geometry_params[3], drv.geometry_params[4], drv.geometry_params[5]};
            const double k_idt_norm = norm3(k_idt);
            Vec3 dir_hat{1.0, 0.0, 0.0};
            if (k_idt_norm > 0.0) {
                dir_hat = {k_idt[0] / k_idt_norm, k_idt[1] / k_idt_norm, k_idt[2] / k_idt_norm};
            }
            const Vec3 idt_center{drv.waveform_params[0], drv.waveform_params[1], drv.waveform_params[2]};
            const double idt_phase0 = drv.geometry_params[6];
            const double idt_half_ap = 0.5 * drv.geometry_params[7];
            const double idt_half_len = 0.5 * drv.waveform_params[3] * drv.waveform_params[4];

            for (int bdr_elem : matched_bdr_elems) {
                if (bdr_elem < 0 || bdr_elem >= submesh.GetNBE()) continue;

                mfem::ElementTransformation *btr = sub_scalar_fespace.GetBdrElementTransformation(bdr_elem);
                const mfem::FiniteElement *bfe = sub_scalar_fespace.GetBE(bdr_elem);
                mfem::Array<int> bdofs;
                sub_scalar_fespace.GetBdrElementDofs(bdr_elem, bdofs);
                const int bnd = bdofs.Size();
                const mfem::IntegrationRule &bir =
                    mfem::IntRules.Get(bfe->GetGeomType(), 2 * bfe->GetOrder() + 2);
                mfem::Vector bshape(bnd);
                mfem::Vector xphys(3);

                for (int q = 0; q < bir.GetNPoints(); ++q) {
                    const mfem::IntegrationPoint &ip = bir.IntPoint(q);
                    btr->SetIntPoint(&ip);
                    const double ws = ip.weight * btr->Weight();
                    bfe->CalcShape(ip, bshape);

                    std::array<Complex, 3> t_rf{};
                    if (drv.drive_kind == 3u) {
                        for (int c = 0; c < 3; ++c) {
                            t_rf[static_cast<size_t>(c)] = Complex(
                                drv.geometry_params[c],
                                drv.geometry_params[3 + c]);
                        }
                    } else {
                        // IDT surface traction with spatial aperture window and exp(i*(phase0 - k_idt . (x - x_c)))
                        btr->Transform(ip, xphys);
                        const Vec3 rel{xphys(0) - idt_center[0], xphys(1) - idt_center[1], xphys(2) - idt_center[2]};
                        const double s_par = dot3(rel, dir_hat);
                        const Vec3 r_perp{
                            rel[0] - s_par * dir_hat[0],
                            rel[1] - s_par * dir_hat[1],
                            rel[2] - s_par * dir_hat[2],
                        };
                        const bool inside_len = (idt_half_len <= 0.0) || (std::abs(s_par) <= idt_half_len);
                        const bool inside_ap = (idt_half_ap <= 0.0) || (norm3(r_perp) <= idt_half_ap);
                        if (!inside_len || !inside_ap) {
                            continue;
                        }
                        const double phase = idt_phase0 - dot3(k_idt, rel);
                        const Complex mod(std::cos(phase), std::sin(phase));
                        for (int c = 0; c < 3; ++c) {
                            t_rf[static_cast<size_t>(c)] = drv.geometry_params[c] * mod;
                        }
                    }

                    for (int i = 0; i < bnd; ++i) {
                        const int mv = (bdofs[i] >= 0) ? bdofs[i] : (-1 - bdofs[i]);
                        for (int c = 0; c < 3; ++c) {
                            const int free_u =
                                pencil.full_u_dof_to_free[static_cast<size_t>(3 * mv + c)];
                            if (free_u < 0) continue;
                            out_f_u[static_cast<size_t>(free_u)] +=
                                (ws * bshape(i)) * t_rf[static_cast<size_t>(c)];
                        }
                    }
                }
            }
        }
    }
    // 3. Lift harmonic piezoelectric Dirichlet / IDT voltage phasors into f_u and f_phi_e:
    //    f_u    += -K_{u,phi_e,fD}(k) * phi_D
    //    f_phi_e = +K_{phi_e,phi_e,fD}(k) * phi_D
    if (pencil.has_piezo) {
        const size_t nu = std::min(out_f_u.size(), pencil.piezo_dirichlet_lift_f_u.size());
        for (size_t i = 0; i < nu; ++i) {
            out_f_u[i] += pencil.piezo_dirichlet_lift_f_u[i];
        }
        if (out_f_phi_opt != nullptr && pencil.n_phi_e > 0) {
            const int n_pd = pencil.n_phi_demag;
            for (int a = 0; a < pencil.n_phi_e && a < static_cast<int>(pencil.piezo_dirichlet_lift_f_phi_e.size()); ++a) {
                const size_t gidx = static_cast<size_t>(n_pd + a);
                if (gidx < out_f_phi_opt->size()) {
                    (*out_f_phi_opt)[gidx] += pencil.piezo_dirichlet_lift_f_phi_e[static_cast<size_t>(a)];
                }
            }
        }
    }
    return true;
}

// ============================================================================
// 2.5D Cross-Section Waveguide Assembler along Canonical z (04 §3.4.4)
// ============================================================================

bool assemble_waveguide_2p5d_template(
    mfem::Mesh &cross_section_mesh_2d,
    const std::vector<ElasticRegionMaterial> &materials,
    const std::vector<int> &essential_u_dofs,
    const double *m0_2d_soa,
    const double *u0_2d_vdofs,
    double gamma0_m_a_s,
    double alpha_uniform,
    double aex_uniform_j_m,
    const std::array<double, 3> &h_ext_a_m,
    bool periodic_x,
    bool periodic_y,
    Waveguide2p5DTemplate &out_template,
    std::string &error)
{
    error.clear();
    out_template = Waveguide2p5DTemplate{};

    if (cross_section_mesh_2d.Dimension() != 2) {
        error = "assemble_waveguide_2p5d_template: requires 2D cross-section mesh in xy-plane";
        return false;
    }
    if (m0_2d_soa == nullptr || u0_2d_vdofs == nullptr) {
        error = "assemble_waveguide_2p5d_template: m0_2d_soa and u0_2d_vdofs must be non-null";
        return false;
    }

    const int n_verts = cross_section_mesh_2d.GetNV();
    const int n_vdofs = 3 * n_verts;

    std::unordered_map<uint32_t, const ElasticRegionMaterial *> mat_by_marker;
    double ms_ref = 0.0, rho_ref = 0.0;
    for (const auto &mat : materials) {
        mat_by_marker[mat.element_marker] = &mat;
        if (mat.is_ferromagnet && mat.ms_a_m > 0.0 && ms_ref == 0.0) ms_ref = mat.ms_a_m;
        if (mat.density_kg_m3 > 0.0 && rho_ref == 0.0) rho_ref = mat.density_kg_m3;
    }
    if (ms_ref <= 0.0) ms_ref = 140.0e3;
    if (rho_ref <= 0.0) rho_ref = 5170.0;

    uint32_t pmask = (periodic_x ? 1u : 0u) | (periodic_y ? 2u : 0u);
    std::vector<int> v_to_pcls;
    const int n_pcls = build_periodic_vertex_map(cross_section_mesh_2d, pmask, v_to_pcls);

    // Identify FM vertices before building tangent frames (passive waveguide substrate may have m0 = 0)
    std::vector<uint8_t> is_fm_v(static_cast<size_t>(n_verts), 0u);
    for (int e = 0; e < cross_section_mesh_2d.GetNE(); ++e) {
        auto it = mat_by_marker.find(static_cast<uint32_t>(cross_section_mesh_2d.GetAttribute(e)));
        if (it != mat_by_marker.end() && it->second->is_ferromagnet) {
            mfem::Array<int> ev;
            cross_section_mesh_2d.GetElementVertices(e, ev);
            for (int a = 0; a < ev.Size(); ++a) {
                is_fm_v[static_cast<size_t>(ev[a])] = 1u;
            }
        }
    }

    if (!build_tangent_frames_masked(
            m0_2d_soa, static_cast<uint32_t>(n_verts), &is_fm_v, out_template.tangent_frames, error)) {
        return false;
    }

    std::vector<int> pcls_to_fm(static_cast<size_t>(n_pcls), -1);
    std::vector<int> v_to_fm_red(static_cast<size_t>(n_verts), -1);
    int n_fm_red = 0;
    for (int v = 0; v < n_verts; ++v) {
        if (!is_fm_v[static_cast<size_t>(v)]) continue;
        const int pc = v_to_pcls[static_cast<size_t>(v)];
        if (pcls_to_fm[static_cast<size_t>(pc)] < 0) {
            pcls_to_fm[static_cast<size_t>(pc)] = n_fm_red++;
        }
        v_to_fm_red[static_cast<size_t>(v)] = pcls_to_fm[static_cast<size_t>(pc)];
    }

    std::vector<std::array<uint8_t, 3>> pcls_ess(static_cast<size_t>(n_pcls), {0u, 0u, 0u});
    for (int d : essential_u_dofs) {
        if (d >= 0 && d < n_vdofs) {
            const int v = d / 3;
            const int c = d % 3;
            pcls_ess[static_cast<size_t>(v_to_pcls[static_cast<size_t>(v)])][static_cast<size_t>(c)] = 1u;
        }
    }
    std::vector<std::array<int, 3>> pcls_to_u(static_cast<size_t>(n_pcls), {-1, -1, -1});
    out_template.full_u_dof_to_free.assign(static_cast<size_t>(n_vdofs), -1);
    int n_u_free = 0;
    for (int v = 0; v < n_verts; ++v) {
        const int pc = v_to_pcls[static_cast<size_t>(v)];
        for (int c = 0; c < 3; ++c) {
            if (pcls_ess[static_cast<size_t>(pc)][static_cast<size_t>(c)]) continue;
            int fd = pcls_to_u[static_cast<size_t>(pc)][static_cast<size_t>(c)];
            if (fd < 0) {
                fd = n_u_free++;
                pcls_to_u[static_cast<size_t>(pc)][static_cast<size_t>(c)] = fd;
            }
            out_template.full_u_dof_to_free[static_cast<size_t>(3 * v + c)] = fd;
        }
    }

    const int n_q = 2 * n_fm_red;
    out_template.n_q = n_q;
    out_template.n_u = n_u_free;
    out_template.gamma0_m_a_s = gamma0_m_a_s;
    out_template.ms_ref_a_m = ms_ref;
    out_template.rho_ref_kg_m3 = rho_ref;

    ComplexCsrBuilder b_K0(n_u_free, n_u_free), b_K1(n_u_free, n_u_free), b_K2(n_u_free, n_u_free);
    ComplexCsrBuilder b_Kr0(n_u_free, n_u_free), b_Kr1(n_u_free, n_u_free), b_Kr2(n_u_free, n_u_free);
    ComplexCsrBuilder b_D0(n_u_free, n_u_free), b_D1(n_u_free, n_u_free), b_D2(n_u_free, n_u_free);
    ComplexCsrBuilder b_M(n_u_free, n_u_free);
    ComplexCsrBuilder b_Aqu0(n_q, n_u_free), b_Aqu1(n_q, n_u_free);
    ComplexCsrBuilder b_Dqu0(n_q, n_u_free), b_Dqu1(n_q, n_u_free);
    ComplexCsrBuilder b_Aqq0(n_q, n_q), b_Aqq2(n_q, n_q);
    ComplexCsrBuilder b_Gqq(n_q, n_q), b_Dqq(n_q, n_q), b_MGqq(n_q, n_q);

    mfem::H1_FECollection fec2d(1, 2);
    mfem::FiniteElementSpace fes2d(&cross_section_mesh_2d, &fec2d, 1);

    bool any_damp = (alpha_uniform > 0.0);
    double fm_area = 0.0;

    for (int e = 0; e < cross_section_mesh_2d.GetNE(); ++e) {
        const uint32_t marker = static_cast<uint32_t>(cross_section_mesh_2d.GetAttribute(e));
        auto it_mat = mat_by_marker.find(marker);
        if (it_mat == mat_by_marker.end()) {
            error = "assemble_waveguide_2p5d_template: missing material for marker " + std::to_string(marker);
            return false;
        }
        const ElasticRegionMaterial &mat = *it_mat->second;
        if (mat.eta_m_per_s > 0.0 || mat.has_kelvin_voigt || mat.rayleigh_beta_s > 0.0) {
            any_damp = true;
        }

        mfem::ElementTransformation *tr = fes2d.GetElementTransformation(e);
        const mfem::FiniteElement *fe = fes2d.GetFE(e);
        mfem::Array<int> edofs;
        fes2d.GetElementDofs(e, edofs);
        const int nd = edofs.Size();

        const int degree = mat.kc3_j_m3 != 0.0 ? 8 : mat.kc2_j_m3 != 0.0 ? 6 : 0;
        const int q_order = degree == 0 ? 2 * fe->GetOrder() + 2 : (degree + 2) * fe->GetOrder();
        const mfem::IntegrationRule &ir = mfem::IntRules.Get(fe->GetGeomType(), q_order);
        mfem::Vector shape(nd);
        mfem::DenseMatrix dshape_ref(nd, 2);
        mfem::DenseMatrix dshape_phys(nd, 2);

        for (int q = 0; q < ir.GetNPoints(); ++q) {
            const mfem::IntegrationPoint &ip = ir.IntPoint(q);
            tr->SetIntPoint(&ip);
            const double w = ip.weight * tr->Weight();
            if (w == 0.0) continue;

            fe->CalcShape(ip, shape);
            fe->CalcDShape(ip, dshape_ref);
            mfem::Mult(dshape_ref, tr->InverseJacobian(), dshape_phys);
            if (mat.is_ferromagnet) fm_area += w;

            // Interpolate m0, 2D static grad_m0, and 2D static grad_u0 (dz m0 = 0, dz u0 = 0)
            Vec3 m0_qp{0.0, 0.0, 0.0};
            Mat3 grad_m0{};
            Mat3 grad_u0{};
            for (int a = 0; a < nd; ++a) {
                const int v = edofs[a];
                const double sa = shape(a);
                const Vec3 &mn = out_template.tangent_frames[static_cast<size_t>(v)].m0;
                for (int c = 0; c < 3; ++c) {
                    m0_qp[c] += sa * mn[c];
                    grad_m0[c][0] += dshape_phys(a, 0) * mn[c];
                    grad_m0[c][1] += dshape_phys(a, 1) * mn[c];
                    const double u0c = u0_2d_vdofs[3 * v + c];
                    grad_u0[c][0] += dshape_phys(a, 0) * u0c;
                    grad_u0[c][1] += dshape_phys(a, 1) * u0c;
                }
            }
            m0_qp = normalize3(m0_qp);
            const Vec6 eps0_voigt{
                grad_u0[0][0], grad_u0[1][1], 0.0,
                grad_u0[2][1], grad_u0[2][0], grad_u0[0][1] + grad_u0[1][0],
            };
            const Vec3 theta0{
                0.5 * grad_u0[2][1],
                -0.5 * grad_u0[2][0],
                0.5 * (grad_u0[1][0] - grad_u0[0][1]),
            };

            // Build real B_perp and B_par (04 §3.4.4 L687-688):
            //   B(k_z) = B_perp + i * k_z * B_par, with B_par containing -phi_a!
            auto build_Bperp = [&](int a) -> std::array<std::array<double, 3>, 6> {
                const double gx = dshape_phys(a, 0);
                const double gy = dshape_phys(a, 1);
                return {{
                    {gx, 0.0, 0.0},
                    {0.0, gy, 0.0},
                    {0.0, 0.0, 0.0},
                    {0.0, 0.0, gy},
                    {0.0, 0.0, gx},
                    {gy, gx, 0.0},
                }};
            };
            auto build_Bpar = [&](int a) -> std::array<std::array<double, 3>, 6> {
                const double sa = shape(a);
                return {{
                    {0.0, 0.0, 0.0},
                    {0.0, 0.0, 0.0},
                    {0.0, 0.0, -sa},
                    {0.0, -sa, 0.0},
                    {-sa, 0.0, 0.0},
                    {0.0, 0.0, 0.0},
                }};
            };

            // Real rotational operators R_perp, R_par: theta(k_z) = (R_perp + i*k_z*R_par) u
            auto build_Rperp = [&](int a) -> Mat3 {
                const double gx = dshape_phys(a, 0);
                const double gy = dshape_phys(a, 1);
                return {{
                    {0.0, 0.0, +0.5 * gy},
                    {0.0, 0.0, -0.5 * gx},
                    {-0.5 * gy, +0.5 * gx, 0.0},
                }};
            };
            auto build_Rpar = [&](int a) -> Mat3 {
                const double sa = shape(a);
                // dz -> -i k_z => +i k_z * (-sa) in R_par
                return {{
                    {0.0, +0.5 * sa, 0.0},
                    {-0.5 * sa, 0.0, 0.0},
                    {0.0, 0.0, 0.0},
                }};
            };

            const bool has_krot = mat.is_ferromagnet && mat.include_lattice_rotation &&
                                  (mat.ku1_j_m3 != 0.0 || mat.ku2_j_m3 != 0.0 || mat.has_cubic_anisotropy());
            const MelcherRotationalPointEval rot_eval =
                has_krot ? evaluate_melcher_rotational_coupling(mat, m0_qp, theta0)
                         : MelcherRotationalPointEval{};

            const bool has_shape_rot = mat.is_ferromagnet && mat.include_shape_rotation && (mat.ms_a_m > 0.0);
            const ShapeRotationPointEval shape_eval =
                has_shape_rot ? evaluate_shape_rotation_coupling(mat, m0_qp, grad_u0)
                              : ShapeRotationPointEval{};

            const double gamma0_wg = (mat.gamma0_m_a_s > 0.0) ? mat.gamma0_m_a_s : gamma0_m_a_s;
            const bool has_barnett =
                mat.is_ferromagnet && mat.include_barnett_gyromagnetic &&
                (alpha_uniform > 0.0) && (mat.ms_a_m > 0.0) && (gamma0_wg > 0.0);
            const double c_rot_wg = has_barnett ? ((alpha_uniform * kMu0 * mat.ms_a_m) / gamma0_wg) : 0.0;

            auto build_gperp0 = [&](int a) -> Vec3 {
                const Vec3 g{dshape_phys(a, 0), dshape_phys(a, 1), 0.0};
                const Vec3 &n0 = mat.shape_normal_lab;
                const double gd = dot3(g, n0);
                return {g[0] - gd * n0[0], g[1] - gd * n0[1], g[2] - gd * n0[2]};
            };
            auto build_gperp1 = [&](int a) -> Vec3 {
                const Vec3 g{0.0, 0.0, -shape(a)};
                const Vec3 &n0 = mat.shape_normal_lab;
                const double gd = dot3(g, n0);
                return {g[0] - gd * n0[0], g[1] - gd * n0[1], g[2] - gd * n0[2]};
            };
            auto build_m0_cross_R_real = [&](const Mat3 &R) -> Mat3 {
                Mat3 C{};
                for (int c = 0; c < 3; ++c) {
                    C[0][c] = m0_qp[1] * R[2][c] - m0_qp[2] * R[1][c];
                    C[1][c] = m0_qp[2] * R[0][c] - m0_qp[0] * R[2][c];
                    C[2][c] = m0_qp[0] * R[1][c] - m0_qp[1] * R[0][c];
                }
                return C;
            };
            auto contract_shape = [&](const Vec3 &ga, const Vec3 &gb) -> double {
                const Vec3 kgb = mat3_vec(shape_eval.k_ss_shape, gb);
                return dot3(ga, kgb);
            };
            auto contract_C = [&](const Mat3 &Ca, const Mat3 &Cb, int ca, int cb) -> double {
                return Ca[0][ca] * Cb[0][cb] + Ca[1][ca] * Cb[1][cb] + Ca[2][ca] * Cb[2][cb];
            };

            auto contract_B = [&](const std::array<std::array<double, 3>, 6> &Ba,
                                  const Mat6 &M6,
                                  const std::array<std::array<double, 3>, 6> &Bb,
                                  int ca, int cb) -> double {
                double s = 0.0;
                for (int p = 0; p < 6; ++p) {
                    double t = 0.0;
                    for (int r = 0; r < 6; ++r) t += M6[p][r] * Bb[r][cb];
                    s += Ba[p][ca] * t;
                }
                return s;
            };

            auto contract_R = [&](const Mat3 &Ra, const Mat3 &K3, const Mat3 &Rb, int ca, int cb) -> double {
                double s = 0.0;
                for (int p = 0; p < 3; ++p) {
                    double t = 0.0;
                    for (int r = 0; r < 3; ++r) t += K3[p][r] * Rb[r][cb];
                    s += Ra[p][ca] * t;
                }
                return s;
            };

            for (int a = 0; a < nd; ++a) {
                const auto Bpa = build_Bperp(a);
                const auto Bza = build_Bpar(a);
                const auto Rpa = build_Rperp(a);
                const auto Rza = build_Rpar(a);
                const Mat3 Cpa = has_barnett ? build_m0_cross_R_real(Rpa) : Mat3{};
                const Mat3 Cza = has_barnett ? build_m0_cross_R_real(Rza) : Mat3{};
                const Vec3 gp0a = has_shape_rot ? build_gperp0(a) : Vec3{};
                const Vec3 gp1a = has_shape_rot ? build_gperp1(a) : Vec3{};
                const int va = edofs[a];
                for (int b = 0; b < nd; ++b) {
                    const auto Bpb = build_Bperp(b);
                    const auto Bzb = build_Bpar(b);
                    const auto Rpb = build_Rperp(b);
                    const auto Rzb = build_Rpar(b);
                    const Mat3 Cpb = has_barnett ? build_m0_cross_R_real(Rpb) : Mat3{};
                    const Mat3 Czb = has_barnett ? build_m0_cross_R_real(Rzb) : Mat3{};
                    const Vec3 gp0b = has_shape_rot ? build_gperp0(b) : Vec3{};
                    const Vec3 gp1b = has_shape_rot ? build_gperp1(b) : Vec3{};
                    const double sh0 = has_shape_rot ? (w * contract_shape(gp0a, gp0b)) : 0.0;
                    const double sh1 = has_shape_rot ? (w * contract_shape(gp0a, gp1b)) : 0.0;
                    const double sh2 = has_shape_rot ? (w * contract_shape(gp1a, gp1b)) : 0.0;
                    const int vb = edofs[b];
                    const double mab = w * mat.density_kg_m3 * shape(a) * shape(b);

                    for (int ca = 0; ca < 3; ++ca) {
                        const int ru = out_template.full_u_dof_to_free[static_cast<size_t>(3 * va + ca)];
                        if (ru < 0) continue;
                        for (int cb = 0; cb < 3; ++cb) {
                            const int cu = out_template.full_u_dof_to_free[static_cast<size_t>(3 * vb + cb)];
                            if (cu < 0) continue;

                            if (ca == cb) {
                                b_M.add(ru, cu, {mab, 0.0});
                                if (mat.eta_m_per_s > 0.0) {
                                    b_D0.add(ru, cu, {mat.eta_m_per_s * mab, 0.0});
                                }
                            }
                            const double k0 = w * contract_B(Bpa, mat.c_lab, Bpb, ca, cb);
                            const double k1 = w * contract_B(Bpa, mat.c_lab, Bzb, ca, cb);
                            const double k2 = w * contract_B(Bza, mat.c_lab, Bzb, ca, cb);
                            b_K0.add(ru, cu, {k0, 0.0});
                            b_K1.add(ru, cu, {k1, 0.0});
                            b_K2.add(ru, cu, {k2, 0.0});

                            if (has_krot) {
                                b_Kr0.add(ru, cu, {w * contract_R(Rpa, rot_eval.k_rot_theta, Rpb, ca, cb), 0.0});
                                b_Kr1.add(ru, cu, {w * contract_R(Rpa, rot_eval.k_rot_theta, Rzb, ca, cb), 0.0});
                                b_Kr2.add(ru, cu, {w * contract_R(Rza, rot_eval.k_rot_theta, Rzb, ca, cb), 0.0});
                            }
                            if (has_shape_rot) {
                                const double n_ab = mat.shape_normal_lab[static_cast<size_t>(ca)] *
                                                    mat.shape_normal_lab[static_cast<size_t>(cb)];
                                b_Kr0.add(ru, cu, {n_ab * sh0, 0.0});
                                b_Kr1.add(ru, cu, {n_ab * sh1, 0.0});
                                b_Kr2.add(ru, cu, {n_ab * sh2, 0.0});
                            }
                            if (mat.has_kelvin_voigt) {
                                b_D0.add(ru, cu, {w * contract_B(Bpa, mat.eta_lab, Bpb, ca, cb), 0.0});
                                b_D1.add(ru, cu, {w * contract_B(Bpa, mat.eta_lab, Bzb, ca, cb), 0.0});
                                b_D2.add(ru, cu, {w * contract_B(Bza, mat.eta_lab, Bzb, ca, cb), 0.0});
                            }
                            if (mat.rayleigh_beta_s > 0.0) {
                                b_D0.add(ru, cu, {mat.rayleigh_beta_s * k0, 0.0});
                                b_D1.add(ru, cu, {mat.rayleigh_beta_s * k1, 0.0});
                                b_D2.add(ru, cu, {mat.rayleigh_beta_s * k2, 0.0});
                            }
                            if (has_barnett) {
                                b_D0.add(ru, cu, {w * c_rot_wg * contract_C(Cpa, Cpb, ca, cb), 0.0});
                                b_D1.add(ru, cu, {w * c_rot_wg * contract_C(Cpa, Czb, ca, cb), 0.0});
                                b_D2.add(ru, cu, {w * c_rot_wg * contract_C(Cza, Czb, ca, cb), 0.0});
                            }
                        }
                    }
                }
            }

            if (!mat.is_ferromagnet || mat.ms_a_m <= 0.0) continue;

            // Magnetic + cross-coupling real k_z-independent blocks A_qu^(0), A_qu^(1)
            Vec3 neg_de_ani_dm{0.0, 0.0, 0.0};
            Mat3 hess_ani{};
            evaluate_magnetic_anisotropy_field_and_hessian(mat, m0_qp, neg_de_ani_dm, hess_ani);
            Vec3 neg_de_mel_dm{0.0, 0.0, 0.0};
            if (mat.mel_kind != MagnetostrictionKind::None) {
                double et = 0.0;
                evaluate_symmetric_mel_energy_and_neg_dm(mat, m0_qp, eps0_voigt, et, neg_de_mel_dm);
            }
            if (has_krot) {
                for (int c = 0; c < 3; ++c) neg_de_mel_dm[c] += rot_eval.neg_de_rot_dm[c];
            }
            if (has_shape_rot) {
                for (int c = 0; c < 3; ++c) neg_de_mel_dm[c] += shape_eval.neg_de_shape_dm[c];
            }
            const Mat3 hess_mel = evaluate_d2_e_mel_dm2(mat, m0_qp, eps0_voigt, theta0);
            const double mu0_ms = kMu0 * mat.ms_a_m;
            double grad_m0_sq = 0.0;
            for (int c = 0; c < 3; ++c) {
                grad_m0_sq += grad_m0[c][0] * grad_m0[c][0] + grad_m0[c][1] * grad_m0[c][1];
            }
            const double mu0_ms_hpar =
                mu0_ms * dot3(m0_qp, h_ext_a_m) + dot3(m0_qp, neg_de_ani_dm) +
                dot3(m0_qp, neg_de_mel_dm) - 2.0 * aex_uniform_j_m * grad_m0_sq;

            Mat3 local_stiff{};
            for (int r = 0; r < 3; ++r) {
                for (int c = 0; c < 3; ++c) {
                    local_stiff[r][c] = ((r == c) ? mu0_ms_hpar : 0.0) + hess_ani[r][c] + hess_mel[r][c];
                }
            }

            std::array<Mat3, 3> d_sigma_dm = evaluate_d_sigma_mag_dm(mat, m0_qp, theta0);
            if (has_shape_rot) {
                const std::array<Mat3, 3> d_sigma_shape = evaluate_d_sigma_shape_dm(mat, m0_qp, grad_u0);
                for (int r = 0; r < 3; ++r) {
                    for (int beta = 0; beta < 3; ++beta) {
                        for (int gamma = 0; gamma < 3; ++gamma) {
                            d_sigma_dm[static_cast<size_t>(r)][beta][gamma] +=
                                d_sigma_shape[static_cast<size_t>(r)][beta][gamma];
                        }
                    }
                }
            }
            const double gyro_pref = mu0_ms / gamma0_wg;

            for (int i = 0; i < nd; ++i) {
                const int vi = edofs[i];
                const int qi = v_to_fm_red[static_cast<size_t>(vi)];
                if (qi < 0) continue;
                const NodalTangentFrame &fi = out_template.tangent_frames[static_cast<size_t>(vi)];
                const Vec3 e_i[2] = {fi.e1, fi.e2};
                const double si = shape(i);

                for (int j = 0; j < nd; ++j) {
                    const int vj = edofs[j];
                    const int qj = v_to_fm_red[static_cast<size_t>(vj)];
                    if (qj < 0) continue;
                    const NodalTangentFrame &fj = out_template.tangent_frames[static_cast<size_t>(vj)];
                    const Vec3 e_j[2] = {fj.e1, fj.e2};
                    const double sj = shape(j);
                    const double grad_xy = dshape_phys(i, 0) * dshape_phys(j, 0) +
                                           dshape_phys(i, 1) * dshape_phys(j, 1);
                    const double mass_ij = w * si * sj;

                    for (int a = 0; a < 2; ++a) {
                        const int row_q = 2 * qi + a;
                        const Vec3 he_a = mat3_vec(local_stiff, e_i[a]);
                        for (int b = 0; b < 2; ++b) {
                            const int col_q = 2 * qj + b;
                            const double e_dot = dot3(e_i[a], e_j[b]);
                            b_Aqq0.add(row_q, col_q, {2.0 * aex_uniform_j_m * w * grad_xy * e_dot +
                                                      mass_ij * dot3(he_a, e_j[b]), 0.0});
                            b_Aqq2.add(row_q, col_q, {2.0 * aex_uniform_j_m * mass_ij * e_dot, 0.0});
                            const double g_proj = dot3(e_i[a], cross3(m0_qp, e_j[b]));
                            b_Gqq.add(row_q, col_q, {gyro_pref * mass_ij * g_proj, 0.0});
                            const double mg = gyro_pref * mass_ij * e_dot;
                            b_MGqq.add(row_q, col_q, {mg, 0.0});
                            if (alpha_uniform > 0.0) {
                                b_Dqq.add(row_q, col_q, {alpha_uniform * mg, 0.0});
                            }
                        }
                    }
                }

                // A_qu^(0) (in-plane d_x, d_y) & A_qu^(1) (out-of-plane gamma=z, enters as -i*k_z*A_qu^(1)!)
                for (int j = 0; j < nd; ++j) {
                    const int vj = edofs[j];
                    const double sj = shape(j);
                    const double gx = dshape_phys(j, 0);
                    const double gy = dshape_phys(j, 1);
                    for (int a = 0; a < 2; ++a) {
                        const int row_q = 2 * qi + a;
                        for (int beta = 0; beta < 3; ++beta) {
                            const int cu = out_template.full_u_dof_to_free[static_cast<size_t>(3 * vj + beta)];
                            if (cu < 0) continue;
                            double s0 = 0.0, s1 = 0.0;
                            for (int r = 0; r < 3; ++r) {
                                const double ear = e_i[a][static_cast<size_t>(r)];
                                s0 += ear * (d_sigma_dm[static_cast<size_t>(r)][beta][0] * gx +
                                             d_sigma_dm[static_cast<size_t>(r)][beta][1] * gy);
                                s1 += ear * (d_sigma_dm[static_cast<size_t>(r)][beta][2] * sj);
                            }
                            b_Aqu0.add(row_q, cu, {w * si * s0, 0.0});
                            b_Aqu1.add(row_q, cu, {w * si * s1, 0.0});
                        }
                    }
                    if (has_barnett) {
                        const Mat3 Cpj = build_m0_cross_R_real(build_Rperp(j));
                        const Mat3 Czj = build_m0_cross_R_real(build_Rpar(j));
                        for (int a = 0; a < 2; ++a) {
                            const int row_q = 2 * qi + a;
                            for (int cb = 0; cb < 3; ++cb) {
                                const int cu = out_template.full_u_dof_to_free[static_cast<size_t>(3 * vj + cb)];
                                if (cu < 0) continue;
                                double d0 = 0.0, d1 = 0.0;
                                for (int p = 0; p < 3; ++p) {
                                    d0 += e_i[a][static_cast<size_t>(p)] * Cpj[p][cb];
                                    d1 += e_i[a][static_cast<size_t>(p)] * Czj[p][cb];
                                }
                                b_Dqu0.add(row_q, cu, {w * c_rot_wg * si * d0, 0.0});
                                b_Dqu1.add(row_q, cu, {w * c_rot_wg * si * d1, 0.0});
                            }
                        }
                    }
                }
            }
        }
    }

    out_template.lossless = !any_damp;
    out_template.fm_area_m2 = fm_area;
    out_template.K_uu_0 = b_K0.finalize(true);
    out_template.K_uu_1 = b_K1.finalize(false);
    out_template.K_uu_2 = b_K2.finalize(true);
    out_template.K_rot_0 = b_Kr0.finalize(false);
    out_template.K_rot_1 = b_Kr1.finalize(false);
    out_template.K_rot_2 = b_Kr2.finalize(false);
    out_template.D_uu_0 = b_D0.finalize(false);
    out_template.D_uu_1 = b_D1.finalize(false);
    out_template.D_uu_2 = b_D2.finalize(false);
    out_template.M_uu = b_M.finalize(true);
    out_template.A_qu_0 = b_Aqu0.finalize(false);
    out_template.A_qu_1 = b_Aqu1.finalize(false);
    out_template.D_qu_barnett_0 = b_Dqu0.finalize(false);
    out_template.D_qu_barnett_1 = b_Dqu1.finalize(false);
    out_template.A_qq_0 = b_Aqq0.finalize(true);
    out_template.A_qq_2 = b_Aqq2.finalize(false);
    out_template.G_qq = b_Gqq.finalize(false);
    out_template.D_qq = b_Dqq.finalize(false);
    out_template.M_G_qq = b_MGqq.finalize(true);
    return true;
}

CoupledMagnonPolaronPencil Waveguide2p5DTemplate::materialize_at_kz(
    double k_z_rad_per_m,
    double target_omega_rad_s) const
{
    CoupledMagnonPolaronPencil p{};
    p.n_q = n_q;
    p.n_phi = 0;
    p.n_u = n_u;
    p.lossless = lossless;
    p.k_rad_per_m = {0.0, 0.0, k_z_rad_per_m};
    p.gamma0_m_a_s = gamma0_m_a_s;
    p.fm_volume_m3 = fm_area_m2; // per unit length along z
    p.ms_ref_a_m = ms_ref_a_m;
    p.rho_ref_kg_m3 = rho_ref_kg_m3;
    p.full_u_dof_to_free = full_u_dof_to_free;
    p.tangent_frames = tangent_frames;

    const double kz = k_z_rad_per_m;
    const double kz2 = kz * kz;

    auto combine_quad = [&](const ComplexCsrMatrix &m0, const ComplexCsrMatrix &m1,
                            const ComplexCsrMatrix &m2, bool keep_diag) -> ComplexCsrMatrix {
        ComplexCsrBuilder b(m0.n_rows, m0.n_cols);
        auto add_m = [&](const ComplexCsrMatrix &m, Complex fac) {
            if (m.empty() || (fac.real() == 0.0 && fac.imag() == 0.0)) return;
            for (int r = 0; r < m.n_rows; ++r) {
                for (int k = m.row_offsets[static_cast<size_t>(r)];
                     k < m.row_offsets[static_cast<size_t>(r + 1)]; ++k) {
                    b.add(r, m.col_indices[static_cast<size_t>(k)], fac * m.values[static_cast<size_t>(k)]);
                }
            }
        };
        auto add_mT = [&](const ComplexCsrMatrix &m, Complex fac) {
            if (m.empty() || (fac.real() == 0.0 && fac.imag() == 0.0)) return;
            for (int r = 0; r < m.n_rows; ++r) {
                for (int k = m.row_offsets[static_cast<size_t>(r)];
                     k < m.row_offsets[static_cast<size_t>(r + 1)]; ++k) {
                    b.add(m.col_indices[static_cast<size_t>(k)], r, fac * m.values[static_cast<size_t>(k)]);
                }
            }
        };
        // M(k_z) = M^(0) + i*k_z*(M^(1) - (M^(1))^T) + k_z^2 * M^(2) (strictly Hermitian!)
        add_m(m0, {1.0, 0.0});
        add_m(m1, {0.0, +kz});
        add_mT(m1, {0.0, -kz});
        add_m(m2, {kz2, 0.0});
        return b.finalize(keep_diag);
    };

    // K_uu(k_z) = K_el(k_z) + K_rot(k_z)
    {
        ComplexCsrMatrix k_el = combine_quad(K_uu_0, K_uu_1, K_uu_2, true);
        if (!K_rot_0.empty() || !K_rot_1.empty() || !K_rot_2.empty()) {
            ComplexCsrMatrix k_rot = combine_quad(K_rot_0, K_rot_1, K_rot_2, false);
            ComplexCsrBuilder b(n_u, n_u);
            for (int r = 0; r < n_u; ++r) {
                for (int k = k_el.row_offsets[static_cast<size_t>(r)];
                     k < k_el.row_offsets[static_cast<size_t>(r + 1)]; ++k) {
                    b.add(r, k_el.col_indices[static_cast<size_t>(k)], k_el.values[static_cast<size_t>(k)]);
                }
                for (int k = k_rot.row_offsets[static_cast<size_t>(r)];
                     k < k_rot.row_offsets[static_cast<size_t>(r + 1)]; ++k) {
                    b.add(r, k_rot.col_indices[static_cast<size_t>(k)], k_rot.values[static_cast<size_t>(k)]);
                }
            }
            p.K_uu = b.finalize(true);
        } else {
            p.K_uu = std::move(k_el);
        }
    }

    p.D_uu = combine_quad(D_uu_0, D_uu_1, D_uu_2, false);
    p.M_uu = M_uu;

    // A_qq(k_z) = A_qq^(0) + k_z^2 * A_qq^(2)
    {
        ComplexCsrBuilder b(n_q, n_q);
        for (int r = 0; r < n_q; ++r) {
            for (int k = A_qq_0.row_offsets[static_cast<size_t>(r)];
                 k < A_qq_0.row_offsets[static_cast<size_t>(r + 1)]; ++k) {
                b.add(r, A_qq_0.col_indices[static_cast<size_t>(k)], A_qq_0.values[static_cast<size_t>(k)]);
            }
            for (int k = A_qq_2.row_offsets[static_cast<size_t>(r)];
                 k < A_qq_2.row_offsets[static_cast<size_t>(r + 1)]; ++k) {
                b.add(r, A_qq_2.col_indices[static_cast<size_t>(k)], kz2 * A_qq_2.values[static_cast<size_t>(k)]);
            }
        }
        p.A_qq = b.finalize(true);
    }
    p.G_qq = G_qq;
    p.D_qq = D_qq;
    p.M_G_qq = M_G_qq;

    // A_qu(k_z) = A_qu^(0) - i * k_z * A_qu^(1), A_uq(k_z) = A_qu(k_z)^H!
    {
        ComplexCsrBuilder b(n_q, n_u);
        for (int r = 0; r < n_q; ++r) {
            for (int k = A_qu_0.row_offsets[static_cast<size_t>(r)];
                 k < A_qu_0.row_offsets[static_cast<size_t>(r + 1)]; ++k) {
                b.add(r, A_qu_0.col_indices[static_cast<size_t>(k)], A_qu_0.values[static_cast<size_t>(k)]);
            }
            for (int k = A_qu_1.row_offsets[static_cast<size_t>(r)];
                 k < A_qu_1.row_offsets[static_cast<size_t>(r + 1)]; ++k) {
                b.add(r, A_qu_1.col_indices[static_cast<size_t>(k)],
                      Complex(0.0, -kz) * A_qu_1.values[static_cast<size_t>(k)]);
            }
        }
        p.A_qu = b.finalize(false);
        p.A_uq = p.A_qu.adjoint();
    }

    // D_qu^Barnett(k_z) = D_qu^(0) + i * k_z * D_qu^(1), D_uq^Barnett(k_z) = D_qu^Barnett(k_z)^H!
    {
        ComplexCsrBuilder b(n_q, n_u);
        for (int r = 0; r < n_q; ++r) {
            if (!D_qu_barnett_0.empty()) {
                for (int k = D_qu_barnett_0.row_offsets[static_cast<size_t>(r)];
                     k < D_qu_barnett_0.row_offsets[static_cast<size_t>(r + 1)]; ++k) {
                    b.add(r, D_qu_barnett_0.col_indices[static_cast<size_t>(k)],
                          D_qu_barnett_0.values[static_cast<size_t>(k)]);
                }
            }
            if (!D_qu_barnett_1.empty()) {
                for (int k = D_qu_barnett_1.row_offsets[static_cast<size_t>(r)];
                     k < D_qu_barnett_1.row_offsets[static_cast<size_t>(r + 1)]; ++k) {
                    b.add(r, D_qu_barnett_1.col_indices[static_cast<size_t>(k)],
                          Complex(0.0, +kz) * D_qu_barnett_1.values[static_cast<size_t>(k)]);
                }
            }
        }
        p.D_qu_barnett = b.finalize(false);
        p.D_uq_barnett = p.D_qu_barnett.adjoint();
    }

    p.build_congruent_scaling(target_omega_rad_s);
    return p;
}

#endif // FULLMAG_HAS_MFEM_STACK

} // namespace fullmag::fem::magnon_polaron
