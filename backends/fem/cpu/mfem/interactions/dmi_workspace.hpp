#pragma once

#include <string>
#include <memory>
#include <vector>

#if FULLMAG_HAS_MFEM_STACK
#include "gpu/cuda/interactions/dmi/dmi_csr_operator.hpp"
#include <mfem.hpp>
#endif

namespace fullmag::fem {

struct Context;

#if FULLMAG_HAS_MFEM_STACK
/*
 * Element-loop scratch for native FEM DMI interactions.
 *
 * Interfacial and bulk DMI share the same per-element MFEM work buffers:
 * signed scalar component values, shape gradients, basis values, residual
 * accumulation, and an optional periodic-projected magnetization input. This
 * module owns scratch lifetime for `DmiRuntimeState::workspace`.
 *
 * It does not own interfacial or bulk DMI physics, field projection, energy accumulation, or effective-field composition.
 */
struct DmiElementWorkspace {
    void reset_vector(std::vector<double> &vector, size_t size);
    void prepare_residual(size_t field_len);
    void prepare_local(int local_ndof);
    void prepare_thread_residuals(int thread_count, size_t field_len);
    void prepare_thread_local(int thread_index, int local_ndof);
    void reduce_thread_residuals(size_t field_len);
    // Serial preparation warms MFEM lazy FE/rule caches before worker entry.
    void prepare_element_evaluation(mfem::FiniteElementSpace &fes, int thread_count);
    std::vector<const mfem::FiniteElement *> element_fes;
    std::vector<const mfem::IntegrationRule *> element_rules;
    std::vector<std::unique_ptr<mfem::IsoparametricTransformation>> transformations_by_thread;
    bool element_parallel_active = false;

    mfem::Array<int> dofs;
    mfem::Vector mx_elem;
    mfem::Vector my_elem;
    mfem::Vector mz_elem;
    mfem::DenseMatrix dshape;
    mfem::Vector shape;
    std::vector<double> residual_xyz;
    std::vector<double> periodic_lumped_mass;
    std::vector<double> periodic_reduced_residual;
    std::vector<double> periodic_reduced_mass;
    std::vector<double> projected_m_xyz;

    std::vector<mfem::Array<int>> dofs_by_thread;
    std::vector<mfem::Vector> mx_elem_by_thread;
    std::vector<mfem::Vector> my_elem_by_thread;
    std::vector<mfem::Vector> mz_elem_by_thread;
    std::vector<mfem::DenseMatrix> dshape_by_thread;
    std::vector<mfem::Vector> shape_by_thread;
    std::vector<std::vector<double>> residual_xyz_by_thread;

    struct CpuDmiCsrCacheEntry {
        bool valid = false;
        const void *mesh_ptr = nullptr;
        const void *fes_ptr = nullptr;
        uint64_t n_nodes = 0;
        int n_elements = 0;
        uint64_t fingerprint = 0;
        GpuDmiCsrHostData csr;
    };
    CpuDmiCsrCacheEntry interfacial_csr_cache;
    CpuDmiCsrCacheEntry bulk_csr_cache;
};

DmiElementWorkspace *dmi_element_workspace(Context &ctx);

/*
 * Validate and project an AoS magnetization input once for both DMI owners.
 * Empty periodic metadata leaves the caller's input untouched; a non-empty
 * map writes the canonical representative values into `projected_m_xyz`.
 */
bool prepare_dmi_periodic_input(
    Context &ctx,
    const std::vector<double> &m_xyz,
    std::vector<double> &projected_m_xyz,
    std::string &error);

bool refresh_dmi_grid_functions_from_magnetization(
    Context &ctx,
    const std::vector<double> &m_xyz,
    std::string &error);

// Sums the weak residual and the lumped mass over each periodic node class
// and writes the class sums back to every member (docs/physics/0810).
bool accumulate_dmi_periodic_residual_and_mass(
    const Context &ctx,
    std::vector<double> &residual_xyz,
    DmiElementWorkspace &workspace,
    std::string &error);
#endif

void destroy_dmi_workspace(Context &ctx);

} // namespace fullmag::fem
