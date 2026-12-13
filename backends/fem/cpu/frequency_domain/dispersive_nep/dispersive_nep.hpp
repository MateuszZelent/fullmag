#pragma once

#include "cpu/frequency_domain/magnon_polaron/magnon_polaron_slepc.hpp"

#include <functional>
#include <string>

namespace fullmag::fem::magnon_polaron::dispersive_nep {

struct Options {
    double frequency_min_hz = 0.0;
    double frequency_max_hz = 0.0;
    double backward_error_tol = 1.0e-8;
    double min_magnetic_participation = 1.0e-8;
    uint32_t max_candidates = 24u;
    std::function<bool()> interrupted;
};

struct ModeCertificate {
    double backward_error = 0.0;
    double acoustic_backward_error = 0.0;
    double potential_backward_error = 0.0;
    double pole_separation = 0.0;
    double magnetic_participation = 0.0;
    uint32_t flags = 0u;
};

struct CertifiedMode {
    UnscaledModeCertification mode;
    ModeCertificate certificate;
};

struct Result {
    bool ok = false;
    std::vector<CertifiedMode> modes;
    uint32_t candidates_found = 0u;
    uint32_t candidates_rejected = 0u;
};

/// Solve the exact pole-retaining finite-slab realization with real-split
/// SLEPc EPS_GNHEP, then certify every retained eigenpair against the original
/// complex Schur operator T(omega) by independently solving Z_u x = K_uq q.
bool solve(
    const CoupledMagnonPolaronPencil &pencil,
    const Options &options,
    Result &out,
    std::string &error);

/// Native diagnostic regression for reusing the fixed dynamic Poisson factor
/// across multiple frequency-dependent candidate certifications.
bool run_poisson_factor_reuse_probe(
    uint32_t &candidate_count,
    uint32_t &factorization_count,
    double &max_potential_backward_error,
    std::string &error);

} // namespace fullmag::fem::magnon_polaron::dispersive_nep
