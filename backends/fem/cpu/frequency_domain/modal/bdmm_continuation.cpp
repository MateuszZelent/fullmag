#include "cpu/frequency_domain/modal/bdmm_continuation.hpp"
#include "cpu/frequency_domain/operators/poisson_airbox_shared_domain.hpp"

#include <algorithm>
#include <cmath>
#include <limits>
#include <optional>
#include <utility>

#if FULLMAG_HAS_MFEM_STACK && FULLMAG_FEM_WITH_SLEPC
#include <petscconf.h>

#include "cpu/frequency_domain/modal/bdmm_ritz.hpp"
#endif

namespace fullmag::fem::frequency_domain {
namespace {

using Scalar = std::complex<double>;
using Column = std::vector<Scalar>;
constexpr std::size_t max_modes = 8;

struct Seed {
    double frequency_hz;
    Column q;
};
thread_local std::optional<std::vector<Seed>> seeds;

#if FULLMAG_HAS_MFEM_STACK && FULLMAG_FEM_WITH_SLEPC && defined(PETSC_HAVE_MUMPS) && !defined(PETSC_USE_COMPLEX)
using Matrix = PoissonAirboxSharedDomainComplexCsrMatrix;

Column action(const Matrix &a, const Column &x)
{
    Column result(a.row_count);
    for (std::size_t r = 0; r < result.size(); ++r) {
        for (auto k = a.row_offsets[r]; k < a.row_offsets[r + 1]; ++k) {
            result[r] += a.values[k] * x[a.column_indices[k]];
        }
    }
    return result;
}

Scalar dot(const Column &x, const Column &y)
{
    Scalar sum{};
    for (std::size_t i = 0; i < x.size(); ++i) {
        sum += std::conj(x[i]) * y[i];
    }
    return sum;
}

void add(Column &x, Scalar alpha, const Column &y)
{
    for (std::size_t i = 0; i < x.size(); ++i) {
        x[i] += alpha * y[i];
    }
}

struct Trial {
    Column q, phi, stiffness, gyro;
};

// Every inverse application gives a pair satisfying the Poisson row for
// THIS q. Perform identical changes of basis on the two fields. Reusing an
// old phi or imposing a second phase on a transported q would violate it.
bool expand(const FloquetSharedDomainSparseModalOperator &op,
            FloquetSharedDomainSparseModalSolveContext &context,
            const Column &input, std::vector<Trial> &basis)
{
    Trial v;
    auto rhs = action(*op.b_qq, input);
    if (!apply_bdmm_shift(context, rhs, v.q, v.phi) ||
        v.q.size() != op.q_complex_dof_count || v.phi.size() != op.phi_dof_count) {
        return false;
    }
    const double original = dot(v.q, v.q).real();
    for (int pass = 0; pass < 2; ++pass) {
        for (const auto &u : basis) {
            const Scalar coefficient = dot(u.q, v.q);
            add(v.q, -coefficient, u.q);
            add(v.phi, -coefficient, u.phi);
        }
    }
    const double norm2 = dot(v.q, v.q).real();
    if (!(original > 0.) || !std::isfinite(original) || !std::isfinite(norm2)) return false;
    // At repeated points the starting vectors can already span an invariant
    // subspace. Signal linear dependence by leaving the basis unchanged.
    if (!(norm2 > 1.e-24 * original)) return true;
    const double scale = 1. / std::sqrt(norm2);
    for (auto &value : v.q) value *= scale;
    for (auto &value : v.phi) value *= scale;
    v.stiffness = action(*op.a_qq, v.q);
    add(v.stiffness, 1., action(*op.a_qphi, v.phi));
    v.gyro = action(*op.b_qq, v.q);
    for (auto &value : v.gyro) value *= Scalar{0., 1.};
    basis.push_back(std::move(v));
    return true;
}

// Diagonalize V* iB V c = (1/omega) V* H V c. Inverting the small
// pencil keeps the positive metric on the right, even for signed modes.
bool project(const FloquetSharedDomainSparseModalOperator &op,
             const std::vector<Trial> &basis, std::size_t count,
             double lower_hz, double upper_hz, double tolerance,
             std::vector<SLEPcModalAcceptedMode> &output)
{
    const int n = static_cast<int>(basis.size());
    Column gyro(n * n), stiffness(n * n);
    for (int j = 0; j < n; ++j) {
        for (int i = 0; i <= j; ++i) {
            gyro[i + j*n] = dot(basis[i].q, basis[j].gyro);
            stiffness[i + j*n] = dot(basis[i].q, basis[j].stiffness);
        }
    }
    const auto frequencies = detail::solve_bdmm_ritz_pencil(
        gyro, stiffness, n, count, lower_hz, upper_hz);
    if (frequencies.size() != count) return false;

    std::vector<SLEPcModalAcceptedMode> modes;
    for (std::size_t rank = 0; rank < count; ++rank) {
        const int j = n - 1 - static_cast<int>(rank);
        const double omega = frequencies[rank];
        Column q(op.q_complex_dof_count), phi(op.phi_dof_count);
        for (int i = 0; i < n; ++i) {
            add(q, gyro[i + j*n], basis[i].q);
            add(phi, gyro[i + j*n], basis[i].phi);
        }
        SLEPcModalAcceptedMode mode;
        if (!certify_bdmm_ritz_mode(op, std::move(q), std::move(phi), omega, tolerance, mode)) {
            return false;
        }
        mode.eigenpair_index = j;
        modes.push_back(std::move(mode));
    }
    if (modes.size() != count) return false;
    // The full-window publisher also performs this check. Reject a rank
    // loss here while a full solve of the current sample is still possible.
    std::vector<detail::CertifiedFloquetModalCandidate> checked;
    for (auto &mode : modes) checked.push_back({std::move(mode), 0.});
    auto independent = detail::finalize_certified_floquet_candidates(
        std::move(checked), op.q_complex_dof_count, op.positive_tangent_mass, count);
    if (!independent.success || independent.accepted_candidates.size() != count) {
        return false;
    }
    for (auto &item : independent.accepted_candidates) output.push_back(std::move(item.mode));
    return true;
}
#endif

} // namespace

BdmmContinuation try_bdmm_continuation(
    const ModalEigenRequest &request,
    FloquetSharedDomainSparseModalSolveContext &context,
    std::vector<SLEPcModalAcceptedMode> &modes)
{
    BdmmContinuation result;
#if FULLMAG_HAS_MFEM_STACK && FULLMAG_FEM_WITH_SLEPC && defined(PETSC_HAVE_MUMPS) && !defined(PETSC_USE_COMPLEX)
    if (!seeds || seeds->empty() || !request.floquet_shared_domain_operator) return result;
    const auto &op = *request.floquet_shared_domain_operator;
    const std::size_t count = seeds->size();
    result.reason = "not_applicable";
    if (count > max_modes || static_cast<int>(count) != request.requested_mode_count ||
        request.completeness_policy != 0 || !modes.empty() ||
        request.phase_convention != FrequencyDomainPhaseConvention::exp_i_omega_t ||
        op.q_complex_dof_count <= 256 || !op.full_descriptor_assembly ||
        !op.positive_tangent_mass || op.perturbative_damping ||
        !op.a_qq || !op.b_qq || !op.a_qphi || !op.a_phiq || !op.p ||
        request.max_outer_iterations != 0 || request.max_linear_iterations != 0) {
        return result;
    }
    for (const auto &seed : *seeds) {
        if (seed.q.size() != op.q_complex_dof_count) return result;
    }
    const auto cancelled = [&] {
        return request.cancel_requested && request.cancel_requested(request.cancel_user_data);
    };

    // Use each of the two counting factorizations as a Krylov pole. The
    // lower inertia must equal the size of the negative potential block:
    // this implies positive magnetic Schur stiffness at the lower edge.
    const double lo = request.frequency_min_hz;
    const double last = seeds->back().frequency_hz;
    const double hi = std::min(request.frequency_max_hz, last + 0.06 * (last - lo));
    if (!(hi > lo && lo >= 0.)) return result;
    result.upper_hz = hi;
    std::int64_t low = 0, high = 0;
    // A jittered probe might cross a mode at the boundary. It would also
    // leave the wrong factor for the next Krylov expansion.
    const auto probe = [&](double hz, std::int64_t &inertia) {
        return !cancelled() && query_floquet_shared_domain_sylvester_inertia(
            op, request.phase_convention, hz, &context, &inertia, nullptr, nullptr,
            /*allow_jitter=*/false);
    };
    result.reason = "lower_inertia";
    if (!probe(lo, low) ||
        low != static_cast<std::int64_t>(op.phi_dof_count)) return result;

    const double tolerance = request.residual_tolerance > 0.
        ? std::min(1.e-10, request.residual_tolerance) : 1.e-10;
    std::vector<Trial> basis;
    basis.reserve(detail::bdmm_max_basis);
    const std::size_t max_blocks = std::min<std::size_t>(24, detail::bdmm_max_basis / count);
    const auto count_interval = [&] {
        result.reason = "upper_inertia";
        if (!probe(hi, high)) return false;
        result.count = high - low;
        if (result.count != static_cast<std::int64_t>(count)) {
            result.reason = "mode_count_changed";
            return false;
        }
        return true;
    };
    for (std::size_t block = 0; block < max_blocks; ++block) {
        if (block == 3 && !count_interval()) return result;
        bool dependent = false;
        for (std::size_t j = 0; j < count; ++j) {
            const Column &input = block == 0 ? (*seeds)[j].q : basis[basis.size() - count].q;
            result.reason = "trial_space_breakdown";
            if (cancelled()) return result;
            ++result.shifted_solves;
            if (!expand(op, context, input, basis)) return result;
            if (result.basis_size == basis.size()) {
                dependent = true;
                break;
            }
            result.basis_size = basis.size();
        }
        if (dependent) {
            if (basis.size() < count || (block < 3 && !count_interval())) return result;
        } else if (block < 3 || ((block + 1) % 3 != 0 && block + 1 != max_blocks)) {
            continue;
        }
        result.reason = "full_residual";
        if (project(op, basis, count, lo, hi, tolerance, modes)) {
            result.used = true;
            result.reason = "certified";
            return result;
        }
        if (dependent) return result;
    }
#else
    (void)request;
    (void)context;
    (void)modes;
#endif
    return result;
}

void remember_bdmm_modes(const std::vector<SLEPcModalAcceptedMode> &modes)
{
    if (!seeds) return;
    seeds->clear();
    if (modes.size() > max_modes) return;
    for (const auto &mode : modes) {
        if (!mode.floquet_descriptor_certified || !mode.floquet_seam_frame_certified ||
            !mode.floquet_gauge_policy_satisfied || !mode.floquet_mode_vector_physical_complex ||
            !(mode.frequency_hz > 0.) || !std::isfinite(mode.frequency_hz)) {
            seeds->clear();
            return;
        }
        seeds->push_back({mode.frequency_hz, mode.mode_vector});
    }
}

std::string BdmmContinuation::diagnostics() const
{
    if (!seeds) return {};
    return std::string(",\"bdmm_continuation\":{\"used\":") + (used ? "true" : "false") +
        ",\"reason\":\"" + reason + "\",\"basis_size\":" + std::to_string(basis_size) +
        ",\"shifted_solves\":" + std::to_string(shifted_solves) +
        ",\"counted_modes\":" + std::to_string(count) +
        ",\"upper_hz\":" + std::to_string(upper_hz) +
        ",\"assembly_cache_hits\":" + std::to_string(bdmm_assembly_cache_hits()) + "}";
}

} // namespace fullmag::fem::frequency_domain

int fullmag_fem_bdmm_path_begin_v1(void)
{
#if FULLMAG_HAS_MFEM_STACK && FULLMAG_FEM_WITH_SLEPC
    using namespace fullmag::fem::frequency_domain;
    if (seeds) return FULLMAG_FEM_ERR_INVALID;
    seeds.emplace();
    begin_bdmm_assembly_cache();
    return FULLMAG_FEM_OK;
#else
    return FULLMAG_FEM_ERR_UNAVAILABLE;
#endif
}

void fullmag_fem_bdmm_path_end_v1(void)
{
#if FULLMAG_HAS_MFEM_STACK && FULLMAG_FEM_WITH_SLEPC
    using namespace fullmag::fem::frequency_domain;
    end_bdmm_assembly_cache();
    seeds.reset();
#endif
}
