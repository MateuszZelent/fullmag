#pragma once

#include <cstdint>
#include <memory>
#include <string>

namespace mfem {
class Mesh;
} // namespace mfem

namespace fullmag::fem::oersted {

struct GpuVectorPotentialOptions {
    double mu0_si = 1.25663706212e-6;
    double relative_tolerance = 1.0e-10;
    int maximum_nd_dofs = 2'000'000;
    int maximum_h1_dofs = 1'000'000;
    std::string boundary_gauge_variant = "tangential_A_h1_0.v1";
};

struct GpuVectorPotentialDiagnostics {
    int nd_dofs = 0;
    int h1_dofs = 0;
    int rt_dofs = 0;
    int n_nd_int = 0;
    int n_h1_int = 0;
    std::string regime;
    double setup_ms = 0.0;
    uint64_t device_solve_count = 0;
    uint64_t hot_loop_h2d_bytes = 0;
    uint64_t hot_loop_d2h_bytes = 0;
    uint64_t hot_loop_host_sync_count = 0;
};

/**
 * Stream-ordered, device-resident OE-F2 H_0(curl) x H^1_0 vector-potential
 * solver powered by cuDSS.
 *
 * Preassembles the mesh-constant sparse operators (L_J, S_beta / K_scaled,
 * C_curl, P_x/P_y/P_z, and M_H1) once at setup and factorizes S_beta (cuDSS LU)
 * and M_H1 (cuDSS SPD) on GPU. Subsequent calls to `evaluate_device()` map a
 * device-resident RT0 current coefficient vector `d_j_rt0` directly into device
 * SoA nodal H_oe buffers (`d_h_oe_{x,y,z}`) on the provided CUDA stream with
 * zero explicit host-device transfers and synchronizations. All evaluations
 * and D2D snapshot operations use the same CUDA stream supplied at creation.
 */
class GpuVectorPotentialSolver {
public:
#if !defined(FULLMAG_HAS_CUDA_RUNTIME) || !FULLMAG_HAS_CUDA_RUNTIME
    GpuVectorPotentialSolver() = default;
    ~GpuVectorPotentialSolver() = default;
    GpuVectorPotentialSolver(const GpuVectorPotentialSolver &) = delete;
    GpuVectorPotentialSolver &operator=(const GpuVectorPotentialSolver &) = delete;
    GpuVectorPotentialSolver(GpuVectorPotentialSolver &&) noexcept = default;
    GpuVectorPotentialSolver &operator=(GpuVectorPotentialSolver &&) noexcept = default;

    static bool available() noexcept { return false; }

    static std::unique_ptr<GpuVectorPotentialSolver> create(
        const mfem::Mesh &,
        const GpuVectorPotentialOptions &,
        void *,
        std::string &error)
    {
        error = "GpuVectorPotentialSolver requires CUDA runtime + cuDSS + MFEM build";
        return nullptr;
    }

    bool evaluate_device(
        const double *, int, double *, double *, double *, int, void *, std::string &error)
    {
        error = "GpuVectorPotentialSolver requires CUDA runtime + cuDSS + MFEM build";
        return false;
    }

    bool save_accepted_field_device(
        const double *, const double *, const double *, int, void *, std::string &error)
    {
        error = "GpuVectorPotentialSolver requires CUDA runtime + cuDSS + MFEM build";
        return false;
    }

    bool restore_accepted_field_device(
        double *, double *, double *, int, void *, std::string &error)
    {
        error = "GpuVectorPotentialSolver requires CUDA runtime + cuDSS + MFEM build";
        return false;
    }

    GpuVectorPotentialDiagnostics diagnostics() const noexcept { return {}; }
#else
    GpuVectorPotentialSolver();
    ~GpuVectorPotentialSolver();

    GpuVectorPotentialSolver(const GpuVectorPotentialSolver &) = delete;
    GpuVectorPotentialSolver &operator=(const GpuVectorPotentialSolver &) = delete;
    GpuVectorPotentialSolver(GpuVectorPotentialSolver &&) noexcept;
    GpuVectorPotentialSolver &operator=(GpuVectorPotentialSolver &&) noexcept;

    static bool available() noexcept;

    static std::unique_ptr<GpuVectorPotentialSolver> create(
        const mfem::Mesh &mesh,
        const GpuVectorPotentialOptions &options,
        void *cuda_stream,
        std::string &error);

    /**
     * Evaluate H_oe = M_H1^{-1} P (1/mu0) C_curl S_beta^{-1} L_J J_RT0
     * completely on device on `cuda_stream` (zero H2D/D2H, zero host sync).
     */
    bool evaluate_device(
        const double *d_j_rt0,
        int rt0_len,
        double *d_h_oe_x,
        double *d_h_oe_y,
        double *d_h_oe_z,
        int n_nodes,
        void *cuda_stream,
        std::string &error);

    /** D2D snapshot of accepted H_oe for RK step attempt rollback. */
    bool save_accepted_field_device(
        const double *d_h_oe_x,
        const double *d_h_oe_y,
        const double *d_h_oe_z,
        int n_nodes,
        void *cuda_stream,
        std::string &error);

    /** D2D restore of accepted H_oe on RK attempt rejection/rollback. */
    bool restore_accepted_field_device(
        double *d_h_oe_x,
        double *d_h_oe_y,
        double *d_h_oe_z,
        int n_nodes,
        void *cuda_stream,
        std::string &error);

    GpuVectorPotentialDiagnostics diagnostics() const noexcept;

private:
    struct Impl;
    std::unique_ptr<Impl> impl_;
#endif
};

} // namespace fullmag::fem::oersted
