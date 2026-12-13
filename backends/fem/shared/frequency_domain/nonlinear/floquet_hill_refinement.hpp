#pragma once

#include "shared/frequency_domain/nonlinear/floquet_hill_spectral.hpp"

#include <limits>
#include <stdexcept>
#include <type_traits>

namespace fullmag::fem::nonlinear::spectral {

// The two eigensolvers have different candidate storage and execution limits.
// Match their selected vectors by the same dimensionless physical criteria.
inline double floquet_distance(Complex left, Complex right, double omega) noexcept
{
    return std::hypot(left.real() - right.real(),
        std::remainder(left.imag() - right.imag(), omega));
}

template <typename EigenCandidate>
double polarization_vector_mismatch(
    const EigenCandidate &coarse,
    const EigenCandidate &refined,
    std::size_t dof,
    std::size_t coarse_harmonics,
    std::size_t refined_harmonics,
    long long harmonic_shift = 0)
{
    const std::size_t coarse_modes = 2u * coarse_harmonics + 1u;
    const std::size_t refined_modes = 2u * refined_harmonics + 1u;
    if (coarse.vector.size() != dof * coarse_modes ||
        refined.vector.size() != dof * refined_modes) {
        return 1.0;
    }
    long double coarse_norm = 0.0L;
    long double refined_norm = 0.0L;
    long double coarse_common_norm = 0.0L;
    long double refined_common_norm = 0.0L;
    Complex overlap{};
    for (int harmonic = -static_cast<int>(coarse_harmonics);
         harmonic <= static_cast<int>(coarse_harmonics); ++harmonic) {
        const long long refined_harmonic = static_cast<long long>(harmonic) - harmonic_shift;
        if (refined_harmonic < -static_cast<long long>(refined_harmonics) ||
            refined_harmonic > static_cast<long long>(refined_harmonics)) {
            continue;
        }
        const std::size_t coarse_mode = static_cast<std::size_t>(
            harmonic + static_cast<int>(coarse_harmonics));
        const std::size_t refined_mode = static_cast<std::size_t>(
            refined_harmonic + static_cast<long long>(refined_harmonics));
        for (std::size_t component = 0u; component < dof; ++component) {
            const Complex a = coarse.vector[coarse_mode * dof + component];
            const Complex b = refined.vector[refined_mode * dof + component];
            overlap += std::conj(a) * b;
            coarse_common_norm += std::norm(a);
            refined_common_norm += std::norm(b);
        }
    }
    for (const Complex &value : coarse.vector) {
        coarse_norm += std::norm(value);
    }
    for (const Complex &value : refined.vector) {
        refined_norm += std::norm(value);
    }
    if (!std::isfinite(coarse_norm) || !std::isfinite(refined_norm) ||
        !std::isfinite(coarse_common_norm) || !std::isfinite(refined_common_norm) ||
        !std::isfinite(overlap.real()) || !std::isfinite(overlap.imag()) ||
        coarse_norm <= 0.0L || refined_norm <= 0.0L ||
        coarse_common_norm <= 0.0L || refined_common_norm <= 0.0L ||
        coarse_common_norm / coarse_norm < 0.5L ||
        refined_common_norm / refined_norm < 0.5L) {
        return 1.0;
    }
    const long double correlation_squared = std::norm(overlap) /
        (coarse_common_norm * refined_common_norm);
    if (!std::isfinite(correlation_squared) || correlation_squared < 0.0L) {
        return 1.0;
    }
    const long double correlation = std::sqrt(correlation_squared);
    if (!std::isfinite(correlation)) {
        return 1.0;
    }
    return std::clamp(1.0 - static_cast<double>(correlation), 0.0, 1.0);
}

template <typename Spectrum, typename EigenCandidate>
std::vector<std::size_t> spectral_cluster_indices(
    const Spectrum &spectrum,
    const EigenCandidate &center,
    double omega,
    bool temporal_replicas)
{
    const double spectral_tolerance = kRelativeSpectralTolerance * omega;
    std::vector<std::size_t> indices;
    for (std::size_t index = 0u; index < spectrum.unique_candidates.size(); ++index) {
        const EigenCandidate &candidate = spectrum.unique_candidates[index];
        const bool same_cluster = temporal_replicas
            ? floquet_distance(candidate.principal_mu, center.principal_mu, omega) <=
                spectral_tolerance
            : std::abs(candidate.raw_mu - center.raw_mu) <= spectral_tolerance;
        if (same_cluster) {
            indices.push_back(index);
        }
    }
    return indices;
}

// Only shifts that leave a common harmonic can contribute to the
// overlap. Check the bound before converting an arbitrary frequency
// difference to an integer, including for very small drive frequencies.
inline bool common_harmonic_shift(
    Complex reference,
    Complex candidate,
    double omega,
    std::size_t maximum,
    long long &shift)
{
    const double offset = std::round((candidate.imag() - reference.imag()) / omega);
    if (!(std::abs(offset) <= static_cast<double>(maximum))) {
        return false;
    }
    shift = static_cast<long long>(offset);
    return true;
}

template <typename Spectrum>
double polarization_cluster_mismatch(
    const Spectrum &coarse,
    const std::vector<std::size_t> &coarse_indices,
    const Spectrum &refined,
    const std::vector<std::size_t> &refined_indices,
    std::size_t dof,
    double omega,
    bool temporal_replicas,
    std::size_t workspace_limit)
{
    if (coarse_indices.empty() || coarse_indices.size() != refined_indices.size() ||
        coarse_indices.front() >= coarse.unique_candidates.size() ||
        refined_indices.front() >= refined.unique_candidates.size()) {
        return 1.0;
    }
    const auto &first = coarse.unique_candidates[coarse_indices.front()];
    const auto &second = refined.unique_candidates[refined_indices.front()];
    if (coarse_indices.size() == 1u) {
        long long shift = 0;
        if (temporal_replicas && !common_harmonic_shift(first.raw_mu, second.raw_mu,
                omega, coarse.harmonics + refined.harmonics, shift)) {
            return 1.0;
        }
        return polarization_vector_mismatch(
            first, second, dof, coarse.harmonics, refined.harmonics, shift);
    }

    // Each raw representative is a finite Fourier window. Align the two
    // folded centers before rounding inter-window shifts, so all members
    // of a multiplet use the same branch even at a zone boundary.
    using Candidate = std::decay_t<decltype(first)>;
    struct Band {
        const Candidate *mode;
        double frequency;
        std::size_t harmonics;
        bool refined;
        std::size_t center;
    };
    const double offset = temporal_replicas
        ? std::remainder(second.principal_mu.imag() - first.principal_mu.imag(), omega)
        : 0.0;
    std::vector<Band> bands;
    bands.reserve(2u * coarse_indices.size());
    const auto add_bands = [&](const Spectrum &spectrum,
                               const std::vector<std::size_t> &indices, bool is_refined) {
        for (const std::size_t index : indices) {
            if (index >= spectrum.unique_candidates.size()) {
                return false;
            }
            const auto &mode = spectrum.unique_candidates[index];
            const double frequency = temporal_replicas
                ? mode.raw_mu.imag() - (is_refined ? offset : 0.0) : 0.0;
            if (!std::isfinite(frequency) ||
                mode.vector.size() != dof * (2u * spectrum.harmonics + 1u)) {
                return false;
            }
            bands.push_back({&mode, frequency, spectrum.harmonics, is_refined, 0u});
        }
        return true;
    };
    if (!add_bands(coarse, coarse_indices, false) || !add_bands(refined, refined_indices, true)) {
        return 1.0;
    }
    std::sort(bands.begin(), bands.end(), [](const Band &a, const Band &b) {
        return a.frequency < b.frequency;
    });
    // Clamp only empty gaps. Coordinates count occupied slots, never an
    // unbounded Floquet zone index, even for arbitrarily slow orbits.
    const std::size_t radius = std::max(coarse.harmonics, refined.harmonics);
    bands.front().center = radius;
    for (std::size_t i = 1u; i < bands.size(); ++i) {
        const double gap = std::round((bands[i].frequency - bands[i - 1u].frequency) / omega);
        bands[i].center = bands[i - 1u].center + static_cast<std::size_t>(
            std::min(gap, static_cast<double>(2u * radius + 1u)));
    }

    // Intersect the two unions of windows. Overlapping bands share each
    // physical harmonic exactly once. Disjoint carriers remain orthogonal.
    std::vector<std::size_t> slots(bands.back().center + radius + 1u, 0u);
    for (const auto &band : bands) {
        for (std::size_t slot = band.center - band.harmonics;
             slot <= band.center + band.harmonics; ++slot) {
            slots[slot] |= band.refined ? 2u : 1u;
        }
    }
    std::size_t common_modes = 0u;
    for (auto &slot : slots) {
        slot = slot == 3u ? ++common_modes : 0u;
    }
    if (common_modes == 0u) {
        return 1.0;
    }
    // Two aligned bases and their two orthonormal copies coexist. Bound
    // growth even if all disjoint carriers happen to share one multiplier.
    if (!dof || coarse_indices.size() > workspace_limit / (4u * sizeof(Complex)) /
        common_modes / dof) {
        throw std::length_error("aligned Hill multiplet exceeds the host certificate workspace");
    }
    std::vector<std::vector<Complex>> coarse_basis;
    std::vector<std::vector<Complex>> refined_basis;
    for (const auto &band : bands) {
        const auto &input = band.mode->vector;
        std::vector<Complex> aligned(common_modes * dof);
        long double full_norm_squared = 0.0L;
        long double common_norm_squared = 0.0L;
        for (std::size_t i = 0u; i < input.size(); ++i) {
            const auto slot = slots[band.center - band.harmonics + i / dof];
            const double power = std::norm(input[i]);
            full_norm_squared += power;
            if (slot != 0u) {
                aligned[(slot - 1u) * dof + i % dof] = input[i];
                common_norm_squared += power;
            }
        }
        if (!std::isfinite(full_norm_squared) || !(full_norm_squared > 0.0L) ||
            common_norm_squared < 0.5L * full_norm_squared) {
            return 1.0;
        }
        (band.refined ? refined_basis : coarse_basis).push_back(std::move(aligned));
    }
    return basis_invariant_subspace_mismatch(coarse_basis, refined_basis);
}

struct SpectralCluster {
    // All neighbors enter the subspace comparison, including the rest of
    // a multiplet cut by the leading-N boundary. Only leading modes can
    // participate in the assignment.
    std::vector<std::size_t> members;
    std::vector<std::size_t> leading;
};

template <typename Spectrum>
std::vector<SpectralCluster> leading_spectral_clusters(
    const Spectrum &spectrum,
    std::size_t count,
    double omega,
    bool temporal_replicas)
{
    std::vector<SpectralCluster> clusters;
    clusters.reserve(count);
    for (std::size_t i = 0u; i < count; ++i) {
        auto members = spectral_cluster_indices(spectrum,
            spectrum.unique_candidates[i], omega, temporal_replicas);
        // Tolerance neighborhoods can overlap without being identical.
        // Reuse a result only when both index sets agree exactly.
        auto found = std::find_if(clusters.begin(), clusters.end(),
            [&](const SpectralCluster &cluster) { return cluster.members == members; });
        if (found == clusters.end()) {
            clusters.push_back({std::move(members), {i}});
        } else {
            found->leading.push_back(i);
        }
    }
    return clusters;
}

struct SpectrumMatch {
    std::size_t refined_index;
    double refinement_error;
};

template <typename Spectrum>
std::vector<SpectrumMatch> minimum_cost_spectrum_matching(
    const Spectrum &coarse,
    const Spectrum &refined,
    std::size_t count,
    double omega,
    bool temporal_replicas,
    std::size_t dof,
    std::size_t workspace_limit = std::numeric_limits<std::size_t>::max())
{
    if (!count || !dof || !std::isfinite(omega) || !(omega > 0.0) ||
        coarse.unique_candidates.size() < count || refined.unique_candidates.size() < count) {
        return {};
    }
    // Each augmenting path can revisit many pairs. Evaluate the physical
    // costs once. The assignment uses a sum, the certificate a maximum.
    struct Cost {
        double total;
        double refinement_error;
    };
    if (count > workspace_limit / sizeof(Cost) / count) {
        throw std::length_error("Hill assignment exceeds the host certificate workspace");
    }
    std::vector<Cost> costs(count * count);
    for (std::size_t i = 0u; i < count; ++i) {
        const auto &a = coarse.unique_candidates[i];
        for (std::size_t j = 0u; j < count; ++j) {
            const auto &b = refined.unique_candidates[j];
            const double distance = temporal_replicas
                ? floquet_distance(a.principal_mu, b.principal_mu, omega)
                : std::abs(a.raw_mu - b.raw_mu);
            // Compare rates and polarizations on the same dimensionless
            // scale in finite samples, periodic cells and traveling waves.
            const double relative = distance / omega;
            costs[i * count + j] = {relative, relative};
        }
    }
    const auto left = leading_spectral_clusters(coarse, count, omega, temporal_replicas);
    const auto right = leading_spectral_clusters(refined, count, omega, temporal_replicas);
    for (const auto &a : left) {
        for (const auto &b : right) {
            const double mismatch = polarization_cluster_mismatch(
                coarse, a.members, refined, b.members, dof, omega, temporal_replicas,
                workspace_limit - costs.size() * sizeof(Cost));
            for (std::size_t i : a.leading) {
                for (std::size_t j : b.leading) {
                    auto &cost = costs[i * count + j];
                    cost.total += mismatch;
                    cost.refinement_error = std::max(cost.refinement_error, mismatch);
                }
            }
        }
    }

    // Hungarian assignment over the same leading-N sets. This permits
    // numerical ordering changes inside a close cluster without allowing a
    // coarse mode to match a refined candidate below the requested boundary.
    std::vector<double> row_potential(count + 1u, 0.0);
    std::vector<double> column_potential(count + 1u, 0.0);
    std::vector<std::size_t> row_at_column(count + 1u, 0u);
    std::vector<std::size_t> previous_column(count + 1u, 0u);
    for (std::size_t row = 1u; row <= count; ++row) {
        row_at_column[0] = row;
        std::size_t current_column = 0u;
        std::vector<double> best_delta(count + 1u,
                                       std::numeric_limits<double>::infinity());
        std::vector<bool> column_used(count + 1u, false);
        do {
            column_used[current_column] = true;
            const std::size_t current_row = row_at_column[current_column];
            double delta = std::numeric_limits<double>::infinity();
            std::size_t next_column = 0u;
            for (std::size_t column = 1u; column <= count; ++column) {
                if (column_used[column]) {
                    continue;
                }
                const auto &cost = costs[(current_row - 1u) * count + column - 1u];
                const double reduced_cost = cost.total - row_potential[current_row] -
                    column_potential[column];
                if (reduced_cost < best_delta[column]) {
                    best_delta[column] = reduced_cost;
                    previous_column[column] = current_column;
                }
                if (best_delta[column] < delta) {
                    delta = best_delta[column];
                    next_column = column;
                }
            }
            if (!std::isfinite(delta) || next_column == 0u) {
                return {};
            }
            for (std::size_t column = 0u; column <= count; ++column) {
                if (column_used[column]) {
                    row_potential[row_at_column[column]] += delta;
                    column_potential[column] -= delta;
                } else {
                    best_delta[column] -= delta;
                }
            }
            current_column = next_column;
        } while (row_at_column[current_column] != 0u);

        do {
            const std::size_t next_column = previous_column[current_column];
            row_at_column[current_column] = row_at_column[next_column];
            current_column = next_column;
        } while (current_column != 0u);
    }

    std::vector<SpectrumMatch> matching(count, {count, 0.0});
    for (std::size_t column = 1u; column <= count; ++column) {
        const std::size_t row = row_at_column[column];
        if (row == 0u || row > count || matching[row - 1u].refined_index != count) {
            return {};
        }
        const auto &cost = costs[(row - 1u) * count + column - 1u];
        matching[row - 1u] = {column - 1u, cost.refinement_error};
    }
    return matching;
}

} // namespace fullmag::fem::nonlinear::spectral
