#include "cpu/frequency_domain/magnon_polaron/magnon_polaron_pencil.hpp"

#include <algorithm>
#include <cmath>
#include <limits>
#include <tuple>
#include <utility>

namespace fullmag::fem::magnon_polaron {

namespace {
Complex conjugate_dot(const std::vector<Complex> &x, const std::vector<Complex> &y) {
    Complex sum{};
    for (size_t i = 0; i < x.size(); ++i) sum += std::conj(x[i]) * y[i];
    return sum;
}
}

bool MTrackSweep::append(const CoupledMagnonPolaronPencil &p, const std::vector<UnscaledModeCertification> &modes,
                         size_t count, std::string &error) {
    if (count > modes.size() || p.M_G_qq.n_rows != p.n_q || p.M_G_qq.n_cols != p.n_q ||
        p.M_uu.n_rows != p.n_u || p.M_uu.n_cols != p.n_u) {
        error = "M_track dimensions do not match assembled reduced magnetic and mechanical masses"; return false;
    }
    if (samples_.empty()) {
        q_map_ = p.full_fm_node_to_reduced;
        u_map_ = p.full_u_dof_to_free;
    } else if (p.full_fm_node_to_reduced != q_map_ || p.full_u_dof_to_free != u_map_) {
        error = "M_track requires identical magnetic and displacement coordinates at neighboring k points"; return false;
    }
    Sample sample;
    sample.previous_norms.reserve(previous_.size());
    sample.current_norms.reserve(count);
    if (count && previous_.size() > sample.products.max_size() / count) {
        error = "M_track overlap matrix exceeds addressable size"; return false;
    }
    sample.products.resize(previous_.size() * count);
    auto mass_apply = [&](const auto &q, const auto &u, auto &gq, auto &mu) {
        if (q.size() != static_cast<size_t>(p.n_q) || u.size() != static_cast<size_t>(p.n_u)) {
            error = "M_track eigenvector shape disagrees with assembled mass"; return false;
        }
        p.M_G_qq.spmv(q, gq); p.M_uu.spmv(u, mu);
        return true;
    };
    auto norm = [&](const auto &q, const auto &u, const auto &gq, const auto &mu, auto &out) {
        const auto g = conjugate_dot(q, gq), m = conjugate_dot(u, mu);
        if (!std::isfinite(std::abs(g)) || !std::isfinite(std::abs(m)) ||
            g.real() < 0 || m.real() < 0 || !(g.real() > 0 || m.real() > 0)) {
            error = "M_track encountered a nonfinite or nonpositive sector norm"; return false;
        }
        out.push_back({g.real(), m.real()});
        return true;
    };
    std::vector<Complex> gq, mu;
    for (const auto &last : previous_) {
        if (!mass_apply(last.q, last.u, gq, mu) ||
            !norm(last.q, last.u, gq, mu, sample.previous_norms)) return false;
    }
    for (size_t j = 0; j < count; ++j) {
        const auto &mode = modes[j];
        const double omega = mode.omega_rad_s.real();
        if (!(omega > 0) || !std::isfinite(omega)) { error = "M_track requires positive finite mode frequencies"; return false; }
        if (!mass_apply(mode.q, mode.u, gq, mu) ||
            !norm(mode.q, mode.u, gq, mu, sample.current_norms)) return false;
        for (size_t i = 0; i < previous_.size(); ++i) {
            sample.products[i * count + j] = {conjugate_dot(previous_[i].q, gq), conjugate_dot(previous_[i].u, mu)};
        }
        mean_omega_ += (omega - mean_omega_) / static_cast<double>(++mode_count_);
    }
    previous_.resize(count);
    for (size_t j = 0; j < count; ++j) {
        previous_[j].q = modes[j].q;
        previous_[j].u = modes[j].u;
    }
    samples_.push_back(std::move(sample));
    return true;
}

bool MTrackSweep::finish(double fixed_ref, std::vector<std::vector<uint32_t>> &branch_ids,
                         double &omega_ref, std::string &error) const {
    omega_ref = fixed_ref > 0 ? fixed_ref : mean_omega_;
    if (mode_count_ && (!(omega_ref > 0) || !std::isfinite(omega_ref))) {
        error = "M_track has no finite angular frequency reference"; return false;
    }
    branch_ids.clear();
    uint64_t next_id = 0;
    for (const auto &sample : samples_) {
        const size_t n = sample.current_norms.size();
        std::vector<uint32_t> current(n, UINT32_MAX);
        std::vector<bool> used(sample.previous_norms.size(), false);
        struct Pair { double overlap; size_t previous, current; };
        std::vector<Pair> pairs;
        pairs.reserve(sample.products.size());
        for (size_t i = 0; i < used.size(); ++i) {
            const auto &a = sample.previous_norms[i];
            const double na = std::sqrt(a[0] + omega_ref * a[1]);
            for (size_t j = 0; j < n; ++j) {
                const auto &b = sample.current_norms[j];
                const auto &ab = sample.products[i * n + j];
                const double nb = std::sqrt(b[0] + omega_ref * b[1]);
                // A common positive factor omega_ref cancels in the normalized overlap.
                const double overlap = std::abs(ab[0] + omega_ref * ab[1]) / na / nb;
                if (!std::isfinite(overlap) || !(na > 0) || !std::isfinite(na) || !(nb > 0) || !std::isfinite(nb)) {
                    error = "M_track could not normalize the Hermitian product"; return false;
                }
                const double summation_error = 64.0 * std::numeric_limits<double>::epsilon() *
                    (1.0 + q_map_.size() + u_map_.size() + a.size());
                if (overlap > 1.0 + summation_error) { error = "M_track violates the mass Cauchy-Schwarz bound"; return false; }
                if (overlap > 0) pairs.push_back({std::min(overlap, 1.0), i, j});
            }
        }
        std::sort(pairs.begin(), pairs.end(), [](const Pair &a, const Pair &b) {
            if (a.overlap != b.overlap) return a.overlap > b.overlap;
            return std::tie(a.previous, a.current) < std::tie(b.previous, b.current);
        });
        for (const auto &pair : pairs) if (!used[pair.previous] && current[pair.current] == UINT32_MAX) {
            current[pair.current] = branch_ids.back()[pair.previous];
            used[pair.previous] = true;
        }
        for (auto &id : current) if (id == UINT32_MAX) {
            if (next_id >= UINT32_MAX) { error = "M_track branch labels exceed uint32 capacity"; return false; }
            id = static_cast<uint32_t>(next_id++);
        }
        branch_ids.push_back(std::move(current));
    }
    return true;
}

} // namespace fullmag::fem::magnon_polaron
