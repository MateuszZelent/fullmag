#include "cpu/frequency_domain/magnon_polaron/magnon_polaron_slepc.hpp"

#if FULLMAG_HAS_MFEM_STACK
#include <algorithm>
#include <array>
#include <cmath>
#include <complex>
#include <cstdint>
#include <limits>
#include <type_traits>
#include <utility>
#include <vector>

namespace fullmag::fem::magnon_polaron {

namespace {

// Every column is an analytic displacement at Gamma, or an exact zero column
// of the assembled stiffness. Residuals are row-scaled to retain soft springs.
bool in_kernel(const ComplexCsrMatrix &a, const std::vector<double> &x) {
    for (int r = 0; r < a.n_rows; ++r) {
        Complex sum{};
        double scale = 0.0;
        for (int j = a.row_offsets[r]; j < a.row_offsets[r + 1]; ++j) {
            const Complex term = a.values[j] * x[a.col_indices[j]];
            sum += term;
            scale += std::abs(term);
        }
        const int row_terms = a.row_offsets[r + 1] - a.row_offsets[r];
        if (!std::isfinite(std::abs(sum)) || !std::isfinite(scale)) return false;
        if (std::abs(sum) > 16.0 * (row_terms + 1) * std::numeric_limits<double>::epsilon() * scale) return false;
    }
    return true;
}

struct RigidDisplacements {
    std::vector<std::vector<double>> vectors;
    std::vector<int> pins;
};

RigidDisplacements lowest_rigid_displacements(const CoupledMagnonPolaronPencil &p) {
    RigidDisplacements basis;
    std::vector<std::vector<double>> echelon;
    auto add = [&](std::vector<double> x) {
        if (x.empty() || !in_kernel(p.K_uu_s, x) || !in_kernel(p.A_qu_s, x) ||
            !in_kernel(p.A_phiu_s, x) || (p.n_p > 0 && !in_kernel(p.B_pu_s, x))) return;
        auto y = x;
        for (size_t j = 0; j < echelon.size(); ++j) {
            const double scale = y[basis.pins[j]];
            for (int i = 0; i < p.n_u; ++i) y[i] -= scale * echelon[j][i];
        }
        const auto largest = [](const auto &v) {
            return std::max_element(v.begin(), v.end(), [](double a, double b) { return std::abs(a) < std::abs(b); });
        };
        const auto pivot = largest(y);
        const double value = *pivot;
        if (std::abs(value) <= 64.0 * std::numeric_limits<double>::epsilon() * std::abs(*largest(x))) return;
        basis.pins.push_back(static_cast<int>(pivot - y.begin()));
        for (auto &v : y) v /= value;
        echelon.push_back(std::move(y));
        const double normalization = std::abs(*largest(x));
        for (auto &v : x) v /= normalization;
        basis.vectors.push_back(std::move(x));
    };
    if (p.k_rad_per_m == std::array<double, 3>{} && !p.full_u_dof_to_free.empty()) {
        for (size_t c = 0; c < 3; ++c) {
            std::vector<double> x(p.n_u);
            bool free = true;
            for (size_t i = c; i < p.full_u_dof_to_free.size(); i += 3) {
                const int u = p.full_u_dof_to_free[i];
                if (u < 0 || u >= p.n_u) { free = false; break; }
                x[u] = 1.0;
            }
            if (free) add(std::move(x));
        }
    }
    for (const auto &v : p.free_rigid_rotations) add(v);
    // Exact zero columns cover isolated algebraic mechanical coordinates in
    // small reference pencils. Never construct a dense null basis on a large mesh.
    if (p.n_u <= 768) {
        std::vector<bool> nonzero(p.n_u);
        for (const auto *a : {&p.K_uu_s, &p.A_qu_s, &p.A_phiu_s, &p.B_pu_s}) {
            if (a->empty()) continue;
            for (size_t j = 0; j < a->values.size(); ++j)
                if (a->values[j] != Complex{}) nonzero[a->col_indices[j]] = true;
        }
        for (int i = 0; i < p.n_u; ++i) if (!nonzero[i]) {
            std::vector<double> x(p.n_u);
            x[i] = 1.0;
            add(std::move(x));
        }
    }
    return basis;
}

} // namespace

bool solve_complete_lowest(const CoupledMagnonPolaronPencil &p, const MagnonPolaronEigenOptions &opts,
                           const LowestDenseOps &ops, MagnonPolaronEigenResult &out, std::string &error)
{
    using Matrix = std::vector<Complex>;
    const int n_alg = p.n_alg();
    const int64_t total = int64_t{p.n_q} + n_alg + 2 * int64_t{p.n_u};
    if (p.n_q < 0 || p.n_phi < 0 || p.n_p < 0 || p.n_u < 0 || total < 1 || total > 768) {
        error = "Lowest cannot certify this pencil by sparse inertia; the complete " +
            std::string(ops.family) + " solver supports at most 768 descriptor DOFs (requested " +
            std::to_string(total) + ")";
        return false;
    }
    const int n = static_cast<int>(total), d = n - n_alg, q = p.n_q;
    if (d == 0) { error = "Lowest pencil has no finite dynamic degrees of freedom"; return false; }
    const auto full_index = [&](int k) { return k < q ? k : k + n_alg; };
    // All dense arrays are column major. 768 bounds index products, cubic work
    // and each square complex array (at most 9 MiB), before vendor workspace.
    ComplexCsrMatrix L, iB;
    p.build_scaled_4block_L_and_iB(L, iB);
    Matrix F(n * n), X(n * (d + n));
    bool real_time_operator = true;
    for (int r = 0; r < n; ++r) {
        for (int j = L.row_offsets[r]; j < L.row_offsets[r + 1]; ++j) {
            const int c = L.col_indices[j];
            if (c >= q && c < q + n_alg) F[r + c * n] = -L.values[j];
            else X[r + (c < q ? c : c - n_alg) * n] = L.values[j];
            real_time_operator = real_time_operator && L.values[j].imag() == 0.0;
        }
        for (int j = iB.row_offsets[r]; j < iB.row_offsets[r + 1]; ++j) {
            F[r + iB.col_indices[j] * n] = iB.values[j];
            real_time_operator = real_time_operator && iB.values[j].real() == 0.0;
        }
    }
    const double eps = std::numeric_limits<double>::epsilon();
    const double round = 32.0 * n * eps;
    auto norm1 = [](const Matrix &a, int rows) {
        double largest = 0.0;
        for (size_t c = 0; c < a.size(); c += rows) {
            double sum = 0.0;
            for (int r = 0; r < rows; ++r) sum += std::abs(a[c + r]);
            if (!std::isfinite(sum)) return std::numeric_limits<double>::infinity();
            largest = std::max(largest, sum);
        }
        return largest;
    };
    Matrix rhs(X.begin(), X.begin() + n * d);
    for (int j = 0; j < n; ++j) X[j + n * (d + j)] = 1.0;
    if (!ops.solve(n, d + n, F, X, error)) return false;
    // The rank of the algebraic block and the error from descriptor elimination
    // also affect the sign of a very small eigenvalue.
    Matrix finv(X.begin() + n * d, X.end()), product_f(n * n);
    X.resize(n * d);
    if (!ops.gemm(n, finv, F, product_f, error)) return false;
    for (int j = 0; j < n; ++j) product_f[j + n * j] -= 1.0;
    const double fnorm = norm1(F, n), inv_fnorm = norm1(finv, n);
    const double f_error = norm1(product_f, n) + round * inv_fnorm * fnorm;
    if (!(f_error < 1.0)) { error = "Lowest cannot resolve the algebraic or mass block of the descriptor"; return false; }
    // Compute F X - L_D using the original sparse source entries.
    for (int c = 0; c < d; ++c) {
        for (int r = 0; r < n; ++r) {
            Complex value{-rhs[r + n * c]};
            for (int j = iB.row_offsets[r]; j < iB.row_offsets[r + 1]; ++j)
                value += iB.values[j] * X[iB.col_indices[j] + n * c];
            for (int j = L.row_offsets[r]; j < L.row_offsets[r + 1]; ++j) {
                const int k = L.col_indices[j];
                if (k >= q && k < q + n_alg) value -= L.values[j] * X[k + n * c];
            }
            rhs[r + n * c] = value;
        }
    }
    const double elimination_error = inv_fnorm / (1.0 - f_error) *
        (norm1(rhs, n) + round * fnorm * norm1(X, n));
    Matrix T(d * d);
    for (int c = 0; c < d; ++c) for (int r = 0; r < d; ++r) T[r + d * c] = X[full_index(r) + n * c];

    // Orthonormal Householder changes of coordinates isolate the *known*
    // invariant zero block. For an undamped rigid displacement its velocity
    // supplies the second member of a zero Jordan chain. Unlike a frequency
    // cutoff this deflation cannot discard a soft but independent oscillator.
    std::vector<std::vector<double>> reflectors;
    const auto rigid = lowest_rigid_displacements(p);
    auto reflect = [&](const std::vector<double> &v, auto &x) {
        using Scalar = typename std::decay_t<decltype(x)>::value_type;
        Scalar dot{};
        for (int i = 0; i < d; ++i) dot += v[i] * x[i];
        for (int i = 0; i < d; ++i) x[i] -= 2.0 * v[i] * dot;
    };
    auto add_reflector = [&](const std::vector<double> &u, int offset) {
        const int first = static_cast<int>(reflectors.size());
        std::vector<double> v(d);
        std::copy(u.begin(), u.end(), v.begin() + offset);
        for (const auto &prev : reflectors) reflect(prev, v);
        std::fill(v.begin(), v.begin() + first, 0.0);
        double norm = 0.0;
        for (int i = first; i < d; ++i) norm = std::hypot(norm, v[i]);
        if (!(norm > 0.0)) return false;
        v[first] += std::copysign(norm, v[first]);
        double length = 0.0;
        for (int i = first; i < d; ++i) length = std::hypot(length, v[i]);
        for (int i = first; i < d; ++i) v[i] /= length;
        for (int c = 0; c < d; ++c) {
            Complex dot{};
            for (int i = first; i < d; ++i) dot += v[i] * T[i + d * c];
            for (int i = first; i < d; ++i) T[i + d * c] -= 2.0 * v[i] * dot;
        }
        for (int r = 0; r < d; ++r) {
            Complex dot{};
            for (int i = first; i < d; ++i) dot += T[r + d * i] * v[i];
            for (int i = first; i < d; ++i) T[r + d * i] -= 2.0 * dot * v[i];
        }
        reflectors.push_back(std::move(v));
        return true;
    };
    for (const auto &u : rigid.vectors) {
        if (!add_reflector(u, q) || (in_kernel(p.D_uu_s, u) && !add_reflector(u, q + p.n_u))) {
            error = "Lowest found dependent structural null directions";
            return false;
        }
    }
    const int z = static_cast<int>(reflectors.size()), m = d - z;
    if (m < 1) { error = "Lowest found no positive nonrigid mode"; return false; }
    double tnorm = 0.0;
    for (auto v : T) tnorm = std::max(tnorm, std::abs(v));
    for (int c = 0; c < z; ++c) for (int r = z; r < d; ++r)
        if (!(std::abs(T[r + d * c]) <= round * tnorm)) {
            error = "Lowest structural zero subspace is not invariant under the finite descriptor";
            return false;
        }
    Matrix A(m * m);
    for (int c = 0; c < m; ++c) for (int r = 0; r < m; ++r) A[r + m * c] = T[z + r + d * (z + c)];
    Matrix lambda(m), V(m * m);
    if (!ops.eig(m, A, lambda, V, error)) return false;

    // Column Gershgorin discs of V^-1 A V certify a complete separation of
    // positive and non-oscillatory roots. Verify the computed inverse by its
    // residual first; a defective or poorly separated basis fails explicitly.
    Matrix inverse(m * m), product(m * m), residual(m * m);
    for (int j = 0; j < m; ++j) inverse[j + m * j] = 1.0;
    if (!ops.solve(m, m, V, inverse, error) ||
        !ops.gemm(m, inverse, V, product, error) || !ops.gemm(m, A, V, residual, error)) return false;
    for (int j = 0; j < m; ++j) product[j + m * j] -= 1.0;
    const double n_inv = norm1(inverse, m), n_v = norm1(V, m), n_a = norm1(A, m);
    const double inv_error = norm1(product, m) + round * n_inv * n_v;
    if (!(inv_error < 1.0)) { error = "Lowest cannot bound the eigenbasis inverse for the complete spectrum"; return false; }
    const double inverse_bound = n_inv / (1.0 - inv_error);
    std::vector<double> radius(m);
    for (int j = 0; j < m; ++j) {
        double rnorm = 0, vnorm = 0;
        for (int r = 0; r < m; ++r) {
            const auto v = V[r + m * j];
            rnorm += std::abs(residual[r + m * j] - lambda[j] * v);
            vnorm += std::abs(v);
        }
        radius[j] = inverse_bound * (rnorm + vnorm * (elimination_error + round * (n_a + std::abs(lambda[j]))));
        if (!std::isfinite(radius[j]) || !std::isfinite(std::abs(lambda[j]))) {
            error = "Lowest complete diagonalization returned a nonfinite eigenpair bound";
            return false;
        }
    }
    std::vector<int> positive;
    for (int j = 0; j < m; ++j) {
        if (lambda[j].real() > radius[j]) { positive.push_back(j); continue; }
        if (lambda[j].real() < -radius[j]) continue;
        // A real time-domain operator is symmetric under omega -> -conj(omega).
        // If only one certified root meets the disc and its mirror it must be
        // purely relaxational. A near-axis complex pair cannot both be omitted.
        const Complex mirror = -std::conj(lambda[j]);
        bool isolated = real_time_operator;
        for (int k = 0; k < m && isolated; ++k) if (k != j)
            isolated = std::min(std::abs(lambda[j] - lambda[k]), std::abs(mirror - lambda[k])) > radius[j] + radius[k];
        if (!isolated) { error = "Lowest cannot separate an oscillatory root from the imaginary axis"; return false; }
    }
    std::sort(positive.begin(), positive.end(), [&](int a, int b) { return lambda[a].real() < lambda[b].real(); });
    if (static_cast<int>(positive.size()) < opts.requested_mode_count) {
        error = "Lowest complete spectrum contains only " + std::to_string(positive.size()) + " positive oscillatory modes";
        return false;
    }
    const size_t count = static_cast<size_t>(opts.requested_mode_count);
    if (count < positive.size()) {
        const int a = positive[count - 1], b = positive[count];
        const double gap = lambda[b].real() - lambda[a].real();
        if (gap <= radius[a] + radius[b] && gap > opts.modal_residual_tol * lambda[b].real()) {
            error = "Lowest cannot resolve the frequency ordering at the requested mode cutoff";
            return false;
        }
    }
    out.modes.clear();
    for (int i = 0; i < opts.requested_mode_count; ++i) {
        const int j = positive[i];
        Matrix y(d), cy(z);
        for (int k = 0; k < m; ++k) y[z + k] = V[k + m * j];
        for (int r = 0; r < z; ++r)
            for (int k = z; k < d; ++k) cy[r] += T[r + d * k] * y[k] / lambda[j];
        // The isolated rigid block N is nilpotent with N^2=0.
        for (int r = 0; r < z; ++r) {
            y[r] = cy[r];
            for (int k = 0; k < z; ++k) y[r] += T[r + d * k] * cy[k] / lambda[j];
        }
        for (auto it = reflectors.rbegin(); it != reflectors.rend(); ++it) reflect(*it, y);
        Matrix phi(p.n_phi), p_tilde(p.n_p);
        for (int r = 0; r < p.n_phi; ++r)
            for (int c = 0; c < d; ++c) phi[r] += X[q + r + n * c] * y[c];
        for (int r = 0; r < p.n_p; ++r)
            for (int c = 0; c < d; ++c) p_tilde[r] += X[q + p.n_phi + r + n * c] * y[c];
        Matrix mag(y.begin(), y.begin() + q), u(y.begin() + q, y.begin() + q + p.n_u),
               v(y.begin() + q + p.n_u, y.end());
        double v_error = 0, v_scale = 0;
        for (int k = 0; k < p.n_u; ++k) {
            const Complex iw_u = Complex{0.0, 1.0} * lambda[j] * u[k];
            v_error += std::norm(v[k] - iw_u);
            v_scale += std::norm(v[k]) + std::norm(iw_u);
        }
        if (!(v_error <= opts.modal_residual_tol * opts.modal_residual_tol * v_scale)) {
            error = "Lowest eigenvector failed the descriptor velocity-displacement identity"; return false;
        }
        auto mode = unscale_and_certify_mode(
            p, lambda[j] * p.scales.omega_ref_rad_s, mag, phi, u, &v,
            p.n_p > 0 ? &p_tilde : nullptr);
        if (!std::isfinite(mode.max_block_residual) || mode.max_block_residual > opts.modal_residual_tol) {
            error = "Lowest positive mode failed the original descriptor block residual";
            return false;
        }
        out.modes.push_back(std::move(mode));
    }
    out.complete_finite_dimension = d;
    out.static_hessian_null_dim = static_cast<int>(rigid.vectors.size());
    out.solver_family = ops.family;
    out.ok = true;
    return true;
}

bool solve_magnon_polaron_lowest(
    const CoupledMagnonPolaronPencil &p, const MagnonPolaronEigenOptions &opts,
    const LowestInertiaQuery &inertia, const LowestWindowSolve &solve_window,
    const LowestFullSolve &solve_full, MagnonPolaronEigenResult &out, std::string &error)
{
    if (opts.requested_mode_count < 1 || !(p.scales.omega_ref_rad_s > 0) ||
        !std::isfinite(p.scales.omega_ref_rad_s)) {
        error = "Lowest requires a positive count and finite frequency reference";
        return false;
    }
    if (!p.lossless) return solve_full(p, opts, out, error);

    auto h = p.build_scaled_static_hessian_3block();
    const auto rigid = lowest_rigid_displacements(p);
    const auto &pins = rigid.pins;
    const int n_alg = p.n_alg();
    const int off_u = p.n_q + n_alg;

    // Removing one independent displacement per known null direction is a
    // congruent restriction on the energetic complement. Pinning only changes
    // this static certificate. The eigensolver receives the original pencil.
    double h_scale = 0.0;
    for (int r = 0; r < h.n_rows; ++r) {
        double row_sum = 0.0;
        for (int a = h.row_offsets[r]; a < h.row_offsets[r + 1]; ++a) row_sum += std::abs(h.values[a]);
        if (!std::isfinite(row_sum)) { error = "Lowest static Hessian contains a nonfinite coefficient"; return false; }
        h_scale = std::max(h_scale, row_sum);
    }
    if (!(h_scale > 0.0) || !std::isfinite(h_scale)) return solve_full(p, opts, out, error);
    const double margin = 32.0 * h.n_rows * std::numeric_limits<double>::epsilon() * h_scale;
    for (int r = 0; r < h.n_rows; ++r) {
        for (int a = h.row_offsets[r]; a < h.row_offsets[r + 1]; ++a) {
            if (h.col_indices[a] == r) {
                h.values[a] -= margin;
                if (std::find(pins.begin(), pins.end(), r - off_u) != pins.end()) h.values[a] += h_scale;
                break;
            }
        }
    }
    int negative = 0;
    double evaluated = 0.0;
    if (!inertia(0.0, &h, negative, evaluated, error)) {
        const auto static_error = error;
        if (solve_full(p, opts, out, error)) { error.clear(); return true; }
        error = static_error + ". " + error;
        return false;
    }
    if (negative != n_alg) return solve_full(p, opts, out, error);

    const int base = n_alg + static_cast<int>(pins.size());
    const int max_positive = p.n_q / 2 + p.n_u - static_cast<int>(pins.size());
    if (opts.requested_mode_count > max_positive) {
        error = "Lowest requested more oscillatory modes than the certified conservative pencil contains";
        return false;
    }
    struct Endpoint { double w; int count; };
    auto query = [&](double w, Endpoint &value) {
        if (!(w > 0) || !std::isfinite(w)) { error = "Lowest endpoint exceeds numeric range"; return false; }
        if (!inertia(w, nullptr, negative, evaluated, error)) return false;
        value = {evaluated, negative - base};
        if (value.count < 0 || value.count > max_positive || !(value.w > 0)) {
            error = "Lowest endpoint inertia is inconsistent with the certified static Hessian";
            return false;
        }
        return true;
    };
    Endpoint hi{}, low{};
    if (!query(p.scales.omega_ref_rad_s, hi)) return false;
    while (hi.count < opts.requested_mode_count) {
        const auto previous = hi;
        if (!query(2.0 * hi.w, hi)) return false;
        if (hi.count < previous.count || !(hi.w > previous.w)) {
            error = "Lowest upper endpoint has nonmonotone inertia";
            return false;
        }
    }
    low = hi;
    while (low.count != 0) {
        const auto previous = low;
        if (!query(0.5 * low.w, low)) return false;
        if (low.count > previous.count || !(low.w < previous.w)) {
            error = "Lowest failed to bracket the positive spectrum against static inertia";
            return false;
        }
        if (low.count >= opts.requested_mode_count) hi = low;
    }
    // A multiple root at the cutoff must stay inside the certified window.
    Endpoint left = low;
    for (int step = 0; step < std::numeric_limits<double>::digits &&
            hi.count > opts.requested_mode_count; ++step) {
        Endpoint mid{};
        if (!query(left.w + 0.5 * (hi.w - left.w), mid)) return false;
        if (!(mid.w > left.w && mid.w < hi.w)) break;
        if (mid.count < left.count || mid.count > hi.count) {
            error = "Lowest subdivision produced nonmonotone inertia";
            return false;
        }
        if (mid.count >= opts.requested_mode_count) hi = mid;
        else left = mid;
        if (left.count == 0) low = left;
        if (hi.count <= opts.requested_mode_count + opts.max_modes_per_window) break;
    }
    auto window = opts;
    window.lowest_positive = false;
    window.certified_static_null_dim = static_cast<int>(pins.size());
    window.use_sylvester_inertia = true;
    window.use_frequency_window = true;
    window.omega_min_rad_s = low.w;
    window.omega_max_rad_s = hi.w;
    if (!solve_window(window, out, error)) return false;
    if (out.min_inertia.nu_neg_herm != base || out.max_inertia.nu_neg_herm != base + hi.count ||
        static_cast<int>(out.modes.size()) != hi.count || hi.count < opts.requested_mode_count) {
        error = "Lowest recovered modes disagree with the complete positive-window inertia count";
        return false;
    }
    out.static_hessian_null_dim = static_cast<int>(pins.size());
    out.base_inertia_matches_kernel = true;
    out.modes.resize(static_cast<size_t>(opts.requested_mode_count));
    return true;
}

} // namespace fullmag::fem::magnon_polaron
#endif
