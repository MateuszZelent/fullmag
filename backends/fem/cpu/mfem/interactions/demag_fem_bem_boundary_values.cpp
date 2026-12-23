/*
 * FEM/BEM demag boundary-values source contract.
 *
 * This source owns BEM boundary potential injection and Dirichlet RHS
 * preparation for the second Fredkin-Koehler potential solve. It does not extract boundary surfaces, solve sparse systems, combine potentials, recover fields, compute energy, or publish telemetry.
 */

#include "cpu/mfem/interactions/demag_fem_bem_boundary_values.hpp"
#include "cpu/mfem/runtime/mfem_host_access.hpp"

#if FULLMAG_HAS_MFEM_STACK
#include <mfem.hpp>
#endif

namespace fullmag::fem {

#if FULLMAG_HAS_MFEM_STACK
bool set_demag_fem_bem_boundary_values(
    const std::vector<int> &boundary_tdofs,
    const std::vector<double> &boundary_values,
    mfem::Vector &boundary_values_global,
    std::string &error)
{
    if (boundary_values.size() != boundary_tdofs.size()) {
        error = "FEM/BEM demag boundary value size mismatch";
        return false;
    }

    boundary_values_global = 0.0;
    double *global_data = audited_host_write(boundary_values_global);
    for (size_t i = 0; i < boundary_tdofs.size(); ++i) {
        const int tdof = boundary_tdofs[i];
        if (tdof >= 0 && tdof < boundary_values_global.Size()) {
            global_data[tdof] = boundary_values[i];
        }
    }
    return true;
}

bool prepare_demag_fem_bem_dirichlet_rhs(
    const std::vector<int> &boundary_tdofs,
    const std::vector<double> &boundary_values,
    mfem::BilinearForm &stiffness_form,
    mfem::Vector &boundary_values_global,
    mfem::Vector &laplace_rhs,
    mfem::Vector &u2,
    std::string &error)
{
    if (!set_demag_fem_bem_boundary_values(
            boundary_tdofs,
            boundary_values,
            boundary_values_global,
            error)) {
        return false;
    }

    stiffness_form.SpMat().Mult(boundary_values_global, laplace_rhs);
    laplace_rhs *= -1.0;
    // Lifted form: solve for w = u2 - g with w = 0 on the boundary. The eliminated
    // rows have a unit diagonal while the interior stiffness scales with the element
    // size in metres. Boundary potentials in the RHS would therefore dominate
    // ||b||_2 and certify an unsolved interior.
    double *laplace_data = audited_host_read_write(laplace_rhs);
    double *u2_data = audited_host_read_write(u2);
    for (int tdof : boundary_tdofs) {
        if (tdof >= 0 && tdof < boundary_values_global.Size() && tdof < laplace_rhs.Size() &&
            tdof < u2.Size()) {
            laplace_data[tdof] = 0.0;
            u2_data[tdof] = 0.0;
        }
    }
    return true;
}

bool apply_demag_fem_bem_dirichlet_values(
    const std::vector<int> &boundary_tdofs,
    const mfem::Vector &boundary_values_global,
    mfem::Vector &u2,
    std::string &error)
{
    if (boundary_values_global.Size() != u2.Size()) {
        error = "FEM/BEM demag Dirichlet lift and u2 have different sizes";
        return false;
    }
    const double *global_data = audited_host_read(boundary_values_global);
    double *u2_data = audited_host_read_write(u2);
    for (int tdof : boundary_tdofs) {
        if (tdof < 0 || tdof >= u2.Size()) {
            error = "FEM/BEM demag Dirichlet lift has an out-of-range boundary DOF";
            return false;
        }
        u2_data[tdof] = global_data[tdof];
    }
    return true;
}
#endif

} // namespace fullmag::fem
