#pragma once

#include "cpu/frequency_domain/modal/floquet_modal_solver.hpp"
#include "fullmag_fem.h"

#include <string>

// This private runner scope is thread-affine. A path owns snapshots, never a
// reference to an MFEM assembly or a live PETSc factor from another sample.
extern "C" {
FULLMAG_FEM_API int fullmag_fem_bdmm_path_begin_v1(void);
FULLMAG_FEM_API void fullmag_fem_bdmm_path_end_v1(void);
}

namespace fullmag::fem::frequency_domain {

struct BdmmContinuation {
    bool used = false;
    const char *reason = "seed";
    std::size_t basis_size = 0;
    std::size_t shifted_solves = 0;
    double upper_hz = 0.;
    std::int64_t count = -1;
    std::string diagnostics() const;
};

BdmmContinuation try_bdmm_continuation(
    const ModalEigenRequest &request,
    FloquetSharedDomainSparseModalSolveContext &context,
    std::vector<SLEPcModalAcceptedMode> &modes);

void remember_bdmm_modes(const std::vector<SLEPcModalAcceptedMode> &modes);

// Apply a factor already computed by the inertia query for the current
// wave vector. The magnetic and potential columns share a normalization.
bool apply_bdmm_shift(
    FloquetSharedDomainSparseModalSolveContext &context,
    const std::vector<std::complex<double>> &rhs,
    std::vector<std::complex<double>> &q,
    std::vector<std::complex<double>> &phi);

bool certify_bdmm_ritz_mode(
    const FloquetSharedDomainSparseModalOperator &op,
    std::vector<std::complex<double>> q,
    std::vector<std::complex<double>> phi,
    double omega, double tolerance, SLEPcModalAcceptedMode &mode);

} // namespace fullmag::fem::frequency_domain
