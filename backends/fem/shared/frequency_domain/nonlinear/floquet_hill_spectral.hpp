#pragma once

#include <algorithm>
#include <cmath>
#include <complex>
#include <cstddef>
#include <utility>
#include <vector>

namespace fullmag::fem::nonlinear::spectral {

using Complex = std::complex<double>;
constexpr double kRelativeSpectralTolerance = 1.0e-8;

inline bool append_independent_column(std::vector<std::vector<Complex>> &basis,
                                     std::vector<Complex> column)
{
    constexpr long double tolerance = 1.0e-12L;
    long double original = 0.0L;
    for (const Complex value : column) original += std::norm(value);
    if (!std::isfinite(original) || !(original > 0.0L)) return false;
    for (int pass = 0; pass < 2; ++pass) {
        for (const auto &direction : basis) {
            Complex coefficient{};
            for (std::size_t i = 0u; i < column.size(); ++i)
                coefficient += std::conj(direction[i]) * column[i];
            for (std::size_t i = 0u; i < column.size(); ++i)
                column[i] -= coefficient * direction[i];
        }
    }
    long double residual = 0.0L;
    for (const Complex value : column) residual += std::norm(value);
    if (!std::isfinite(residual) || residual <= tolerance * original) return false;
    const double scale = 1.0 / std::sqrt(static_cast<double>(residual));
    if (!std::isfinite(scale) || !(scale > 0.0)) return false;
    for (Complex &value : column) {
        value *= scale;
        if (!std::isfinite(value.real()) || !std::isfinite(value.imag())) return false;
    }
    basis.push_back(std::move(column));
    return true;
}

inline double basis_invariant_subspace_mismatch(
    const std::vector<std::vector<Complex>> &left_basis,
    const std::vector<std::vector<Complex>> &right_basis)
{
    if (left_basis.empty() || left_basis.size() != right_basis.size() ||
        left_basis.front().empty()) return 1.0;
    const std::size_t dimension = left_basis.front().size();
    const auto orthonormalize = [dimension](const auto &basis) {
        std::vector<std::vector<Complex>> result;
        result.reserve(basis.size());
        for (const auto &column : basis) {
            if (column.size() != dimension || !append_independent_column(result, column))
                return std::vector<std::vector<Complex>>{};
        }
        return result;
    };
    const auto left = orthonormalize(left_basis);
    const auto right = orthonormalize(right_basis);
    if (left.size() != left_basis.size() || right.size() != right_basis.size() ||
        left.size() != right.size() || left.empty()) return 1.0;
    long double overlap_squared = 0.0L;
    for (const auto &a : left) for (const auto &b : right) {
        Complex overlap{};
        for (std::size_t i = 0u; i < dimension; ++i) overlap += std::conj(a[i]) * b[i];
        if (!std::isfinite(overlap.real()) || !std::isfinite(overlap.imag())) return 1.0;
        overlap_squared += std::norm(overlap);
    }
    if (!std::isfinite(overlap_squared)) return 1.0;
    const double fraction = std::clamp(
        static_cast<double>(overlap_squared / left.size()), 0.0, 1.0);
    return std::isfinite(fraction) ? 1.0 - fraction : 1.0;
}

template <typename Candidate>
bool shifted_hill_vector_overlap(const Candidate &reference, const Candidate &candidate,
                                std::size_t dof, std::size_t harmonics, long long shift)
{
    const std::size_t dimension = dof * (2u * harmonics + 1u);
    if (reference.vector.size() != dimension || candidate.vector.size() != dimension) return false;
    long double reference_norm = 0.0L, candidate_norm = 0.0L;
    long double reference_common = 0.0L, candidate_common = 0.0L;
    Complex overlap{};
    for (const Complex value : reference.vector) reference_norm += std::norm(value);
    for (const Complex value : candidate.vector) candidate_norm += std::norm(value);
    for (long long h = -static_cast<long long>(harmonics);
         h <= static_cast<long long>(harmonics); ++h) {
        const long long shifted = h - shift;
        if (shifted < -static_cast<long long>(harmonics) ||
            shifted > static_cast<long long>(harmonics)) continue;
        const std::size_t ri = static_cast<std::size_t>(h + static_cast<long long>(harmonics)) * dof;
        const std::size_t ci = static_cast<std::size_t>(shifted + static_cast<long long>(harmonics)) * dof;
        for (std::size_t c = 0u; c < dof; ++c) {
            const Complex a = reference.vector[ri + c], b = candidate.vector[ci + c];
            reference_common += std::norm(a);
            candidate_common += std::norm(b);
            overlap += std::conj(a) * b;
        }
    }
    if (!(reference_norm > 0.0L) || !(candidate_norm > 0.0L) ||
        !(reference_common > 0.0L) || !(candidate_common > 0.0L) ||
        std::min(reference_common / reference_norm, candidate_common / candidate_norm) < 0.5L) return false;
    const long double correlation = std::norm(overlap) / (reference_common * candidate_common);
    return correlation >= 1.0L - (shift == 0 ? 1.0e-12L : 1.0e-8L);
}

template <typename Candidate>
bool shifted_hill_vector_in_subspace(const Candidate &reference,
    const std::vector<const Candidate *> &candidates, std::size_t dof,
    std::size_t harmonics, long long shift)
{
    const std::size_t dimension = dof * (2u * harmonics + 1u);
    if (reference.vector.size() != dimension || candidates.empty()) return false;
    std::vector<std::size_t> reference_indices, candidate_indices;
    for (long long h = -static_cast<long long>(harmonics);
         h <= static_cast<long long>(harmonics); ++h) {
        const long long shifted = h - shift;
        if (shifted < -static_cast<long long>(harmonics) ||
            shifted > static_cast<long long>(harmonics)) continue;
        const std::size_t r = static_cast<std::size_t>(h + static_cast<long long>(harmonics)) * dof;
        const std::size_t c = static_cast<std::size_t>(shifted + static_cast<long long>(harmonics)) * dof;
        for (std::size_t j = 0u; j < dof; ++j) {
            reference_indices.push_back(r + j);
            candidate_indices.push_back(c + j);
        }
    }
    long double full = 0.0L, common = 0.0L;
    std::vector<Complex> target;
    target.reserve(reference_indices.size());
    for (const Complex value : reference.vector) full += std::norm(value);
    for (const std::size_t i : reference_indices) {
        target.push_back(reference.vector[i]);
        common += std::norm(reference.vector[i]);
    }
    if (!(full > 0.0L) || !(common > 0.0L) || common / full < 0.5L) return false;
    std::vector<std::vector<Complex>> basis;
    for (const Candidate *candidate : candidates) {
        if (candidate == nullptr || candidate->vector.size() != dimension) continue;
        long double candidate_full = 0.0L, candidate_common = 0.0L;
        std::vector<Complex> column;
        column.reserve(candidate_indices.size());
        for (const Complex value : candidate->vector) candidate_full += std::norm(value);
        for (const std::size_t i : candidate_indices) {
            column.push_back(candidate->vector[i]);
            candidate_common += std::norm(candidate->vector[i]);
        }
        if (!(candidate_full > 0.0L) || !(candidate_common > 0.0L) ||
            candidate_common / candidate_full < 0.5L) continue;
        if (append_independent_column(basis, std::move(column)) &&
            basis.size() >= target.size()) break;
    }
    if (basis.empty()) return false;
    long double projected = 0.0L;
    for (const auto &direction : basis) {
        Complex coefficient{};
        for (std::size_t i = 0u; i < target.size(); ++i)
            coefficient += std::conj(direction[i]) * target[i];
        projected += std::norm(coefficient);
    }
    return projected / common >= 1.0L - 1.0e-8L;
}

template <typename Candidate>
bool same_shifted_hill_vector(const Candidate &reference, const Candidate &candidate,
                              std::size_t dof, std::size_t harmonics, double omega)
{
    const double offset = (candidate.raw_mu.imag() - reference.raw_mu.imag()) / omega;
    if (!std::isfinite(offset) || std::abs(offset) > static_cast<double>(2u * harmonics) + 0.25)
        return false;
    const long long shift = std::llround(offset);
    const Complex aligned = candidate.raw_mu - Complex(0.0, static_cast<double>(shift) * omega);
    return std::abs(aligned - reference.raw_mu) <= kRelativeSpectralTolerance * omega &&
        shifted_hill_vector_overlap(reference, candidate, dof, harmonics, shift);
}

template <typename Candidate>
void retain_independent_gamma_modes(std::vector<Candidate> &modes,
    std::size_t dof, std::size_t harmonics, double omega, bool temporal_replicas = true)
{
    if (modes.size() < 3u) return;
    const long long max_shift = static_cast<long long>(temporal_replicas ? 2u * harmonics : 0u);
    const double tolerance = kRelativeSpectralTolerance * omega;
    std::vector<bool> assigned(modes.size(), false), redundant(modes.size(), false);
    std::vector<std::pair<std::size_t, long long>> cluster;
    for (std::size_t first = 0u; first < modes.size(); ++first) {
        if (assigned[first]) continue;
        cluster.clear();
        for (std::size_t j = first; j < modes.size(); ++j) {
            if (assigned[j]) continue;
            const Complex delta = modes[j].raw_mu - modes[first].raw_mu;
            const double offset = delta.imag() / omega;
            if (std::abs(offset) > static_cast<double>(max_shift) + 0.25) continue;
            const long long shift = std::llround(offset);
            if (std::abs(delta - Complex(0.0, static_cast<double>(shift) * omega)) <= tolerance) {
                assigned[j] = true;
                cluster.emplace_back(j, shift);
            }
        }
        if (cluster.size() < 3u) continue;
        const std::size_t dimension = dof * (2u * harmonics + 1u +
            2u * static_cast<std::size_t>(max_shift));
        std::vector<std::vector<Complex>> basis;
        basis.reserve(cluster.size());
        for (const auto &[index, shift] : cluster) {
            std::vector<Complex> column(dimension);
            const std::size_t offset = static_cast<std::size_t>(max_shift + shift) * dof;
            std::copy(modes[index].vector.begin(), modes[index].vector.end(),
                      column.begin() + static_cast<std::ptrdiff_t>(offset));
            redundant[index] = !append_independent_column(basis, std::move(column));
        }
    }
    std::size_t kept = 0u;
    for (std::size_t i = 0u; i < modes.size(); ++i) {
        if (redundant[i]) continue;
        if (kept != i) modes[kept] = std::move(modes[i]);
        ++kept;
    }
    modes.resize(kept);
}

} // namespace fullmag::fem::nonlinear::spectral
