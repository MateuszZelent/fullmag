#pragma once

#include "fullmag_fem.h"
#include "core/fem_marker_map.hpp"

#include <memory>
#include <string>
#include <vector>

namespace mfem {
class Coefficient;
class Device;
class FiniteElementCollection;
class FiniteElementSpace;
class GridFunction;
class H1_FECollection;
class Mesh;
class Vector;
}

namespace fullmag::fem {

struct Context;

/*
 * Runtime state for actual MFEM context selection handles.
 *
 * The state owns the selected CUDA device index observed during MFEM
 * initialization, a non-owning view of the process Device, the base mesh/FES/GridFunction
 * lifecycle handles, and reusable host component buffers used to initialize or
 * refresh the magnetization GridFunctions. Exchange operators, Poisson demag
 * resources, and CUDA streams stay in their dedicated runtime owners.
 */
struct MfemContextRuntimeState {
    int selected_device_index = -1;
    fullmag_cuda_wait_mode_provenance_v1 cuda_wait_mode_provenance{
        FULLMAG_CUDA_WAIT_MODE_PROVENANCE_ABI_V1,
        static_cast<uint32_t>(sizeof(fullmag_cuda_wait_mode_provenance_v1)),
        FULLMAG_CUDA_WAIT_MODE_REQUEST_DEFAULT,
        FULLMAG_CUDA_WAIT_MODE_RESOLUTION_CUDA_DEFAULT,
        FULLMAG_CUDA_WAIT_MODE_EFFECTIVE_UNKNOWN,
        0};
    bool cuda_wait_mode_provenance_valid = false;
    mfem::Device *device = nullptr;
    std::vector<double> m_x;
    std::vector<double> m_y;
    std::vector<double> m_z;
    mfem::Mesh *mesh = nullptr;
    mfem::FiniteElementCollection *fec = nullptr;
    mfem::FiniteElementSpace *fes = nullptr;
    mfem::GridFunction *gf_mx = nullptr;
    mfem::GridFunction *gf_my = nullptr;
    mfem::GridFunction *gf_mz = nullptr;
    mfem::Vector *true_mx = nullptr;
    mfem::Vector *true_my = nullptr;
    mfem::Vector *true_mz = nullptr;
    mfem::GridFunction *gf_a = nullptr;
    mfem::GridFunction *gf_ms = nullptr;
    mfem::Coefficient *a_coeff = nullptr;
    mfem::Coefficient *ms_coeff = nullptr;
    FemMarkerMaps marker_maps;
    bool ready = false;
};

/*
 * Initialize, publish, and destroy the native MFEM runtime context.
 *
 * This module owns MFEM device creation, mesh/FES/GridFunction allocation,
 * host-to-MFEM initialization of magnetization/material fields, exchange
 * operator bootstrap, legacy sparse exchange upload, and deterministic teardown
 * of MFEM-owned runtime pointers. It must not own physical interactions,
 * timestep integration, or step telemetry.
 */
#if FULLMAG_HAS_MFEM_STACK
// P2 needs actual mesh edge indices before importing the initial state. Hold
// unpublished objects in dependency order until normal runtime initialization.
struct PreparedMfemMagnetization {
    PreparedMfemMagnetization();
    ~PreparedMfemMagnetization();
    std::unique_ptr<mfem::Mesh> mesh;
    FemMarkerMaps marker_maps;
    std::unique_ptr<mfem::H1_FECollection> fec;
    std::unique_ptr<mfem::FiniteElementSpace> fes;
};
bool prepare_quadratic_magnetization(
    Context &ctx, PreparedMfemMagnetization &prepared, std::string &error);
bool context_initialize_mfem(
    Context &ctx, std::string &error, PreparedMfemMagnetization *prepared = nullptr);
bool context_upload_mfem_exchange_to_gpu_state(Context &ctx, std::string &error);
void context_destroy_mfem(Context &ctx);
void release_owned_mfem_device() noexcept;
#endif

} // namespace fullmag::fem
