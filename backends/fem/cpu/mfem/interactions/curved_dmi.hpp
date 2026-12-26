#pragma once

#if FULLMAG_HAS_MFEM_STACK
#include "context.hpp"
#include "core/fem_material_runtime.hpp"
#include "cpu/mfem/runtime/curved_tet_quadrature.hpp"
#include "dmi_weak_residual.hpp"
#include "fem_common.hpp"

#include <array>
#include <cmath>
#include <cstddef>
#include <string>
#include <vector>

namespace fullmag::fem {

// The affine P1 CSR is not an operator on a mapped cell. Evaluate each
// gradient in physical coordinates and use the same material projection
// as the exchange weak form, without modifying persistent GridFunctions.
inline bool compute_curved_dmi_field(
    const Context &ctx, mfem::Mesh &mesh, mfem::FiniteElementSpace &space,
    bool bulk, const std::vector<double> &m, std::vector<double> &field,
    double *energy, std::string &error)
{
    const std::size_t n = ctx.mesh.n_nodes;
    const auto &dmi = ctx.dmi;
    const auto &mat = ctx.material_fields;
    const auto &D = bulk ? mat.Dbulk_field : mat.Dind_field;
    const bool conventional = !bulk && dmi.interfacial_enabled;
    const bool rotated = !bulk && dmi.rotated_interfacial_enabled;
    const bool normal_field = conventional && (!dmi.interface_normal_x_field.empty() ||
        !dmi.interface_normal_y_field.empty() || !dmi.interface_normal_z_field.empty());
    if (!mesh.GetNodes() || space.GetMesh() != &mesh ||
        ctx.base_plan.fe_order != 1 || space.GetNDofs() != static_cast<int>(n) ||
        ctx.exchange.mfem.use_consistent_mass || !ctx.mesh.periodic_reduced_node.empty() ||
        (mfem::Device::IsConfigured() && mfem::Device::Allows(mfem::Backend::CUDA_MASK)) ||
        m.size() != 3*n || field.size() != m.size() ||
        ctx.mesh.magnetic_element_mask.size() != static_cast<std::size_t>(mesh.GetNE()) ||
        ctx.mesh.magnetic_node_mask.size() != n || (!D.empty() && D.size() != n) ||
        (normal_field && (dmi.interface_normal_x_field.size() != n ||
                          dmi.interface_normal_y_field.size() != n ||
                          dmi.interface_normal_z_field.size() != n))) {
        error = "Curved DMI requires a mapped CPU P1 mesh, complete fields and lumped material mass";
        return false;
    }
    std::vector<double> weights;
    if (!compute_ms_weighted_nodal_mass(ctx, weights, error)) return false;
    if (weights.size() != n) {
        error = "Curved DMI material weight count does not match P1";
        return false;
    }
    // A single mapped gradient times det J leaves a quadratic cofactor.
    // Including a P1 test function and D(x), the integrand has degree <= 4.
    const auto &rule = curved_tet_rule<4>();
    mfem::Array<int> dofs;
    mfem::Vector shape(4);
    mfem::DenseMatrix gradient(4, 3);
    std::vector<double> residual(3*n, 0.);
    for (int e = 0; e < mesh.GetNE(); ++e) {
        if (!ctx.mesh.magnetic_element_mask[e]) continue;
        const auto *fe = space.GetFE(e);
        auto *transformation = space.GetElementTransformation(e);
        space.GetElementDofs(e, dofs);
        if (!fe || !transformation || transformation->Order() != 2 || fe->GetDof() != 4 ||
            fe->GetGeomType() != mfem::Geometry::TETRAHEDRON || dofs.Size() != 4) {
            error = "Curved DMI requires a quadratic tetrahedral map at cell " + std::to_string(e);
            return false;
        }
        for (int i = 0; i < 4; ++i) {
            if (dofs[i] < 0 || static_cast<std::size_t>(dofs[i]) >= n ||
                !ctx.mesh.magnetic_node_mask[dofs[i]]) {
                error = "Curved DMI has an invalid active DOF at cell " + std::to_string(e);
                return false;
            }
        }
        for (int q = 0; q < rule.GetNPoints(); ++q) {
            const auto &ip = rule.IntPoint(q);
            transformation->SetIntPoint(&ip);
            DmiElementData data{};
            data.weight = ip.weight * transformation->Weight();
            if (!(data.weight > 0.) || !std::isfinite(data.weight)) {
                error = "Invalid curved DMI weight at cell " + std::to_string(e);
                return false;
            }
            fe->CalcShape(ip, shape);
            fe->CalcPhysDShape(*transformation, gradient);
            double db = 0.;
            double normal[3]{};
            for (int i = 0; i < 4; ++i) {
                const auto id = static_cast<std::size_t>(dofs[i]);
                const double coeff = D.empty() ? (bulk ? dmi.bulk_D : dmi.interfacial_D) : D[id];
                db += shape(i) * coeff;
                if (normal_field) {
                    normal[0] += shape(i) * coeff * dmi.interface_normal_x_field[id];
                    normal[1] += shape(i) * coeff * dmi.interface_normal_y_field[id];
                    normal[2] += shape(i) * coeff * dmi.interface_normal_z_field[id];
                }
                for (int a = 0; a < 3; ++a) {
                    const double value = m[3*id+a];
                    data.m_q[a] += shape(i)*value;
                    for (int b = 0; b < 3; ++b) data.grad_m[a][b] += gradient(i,b)*value;
                }
            }
            for (int i = 0; i < 4; ++i) {
                auto *row = residual.data() + 3u*static_cast<std::size_t>(dofs[i]);
                data.shape = shape(i);
                for (int j = 0; j < 3; ++j) data.grad_shape[j] = gradient(i,j);
                if (bulk) dmi_accumulate_bulk_residual(data, db, row);
                if (conventional) {
                    dmi_accumulate_interfacial_residual(data,
                        normal_field ? normal : dmi.interface_normal.data(), normal_field ? 1. : db, row);
                }
                if (rotated) dmi_accumulate_rotated_interfacial_residual(data, dmi.rotated_interfacial_D, row);
            }
        }
    }
    long double integral = 0.;
    for (std::size_t i = 0; i < n; ++i) {
        if (!ctx.mesh.magnetic_node_mask[i]) continue;
        if (!(weights[i] > 0.) || !std::isfinite(weights[i])) {
            error = "Invalid curved DMI mass at DOF " + std::to_string(i);
            return false;
        }
        for (int a = 0; a < 3; ++a) {
            const auto index = 3*i+a;
            field[index] = -residual[index] / (kMu0 * weights[i]);
            if (!std::isfinite(field[index])) {
                error = "Nonfinite curved DMI field at DOF " + std::to_string(i);
                return false;
            }
            // All three DMI invariants are homogeneous quadratics in m.
            if (energy) integral += .5L*residual[index]*m[index];
        }
    }
    if (energy && !std::isfinite(static_cast<double>(integral))) {
        error = "Nonfinite curved DMI energy";
        return false;
    }
    if (energy) *energy = static_cast<double>(integral);
    return true;
}

} // namespace fullmag::fem
#endif
