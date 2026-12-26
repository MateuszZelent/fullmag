/*
 * Bulk DMI source contract.
 *
 * This source owns the bulk/Bloch weak-residual element loop, optional periodic
 * input projection, no-MFEM active error, lumped-mass H_DMI projection, and
 * joule energy accumulation. It does not own interfacial DMI, shared scratch
 * lifetime, top-level plan import, or LLG torque conversion.
 */
#include "cpu/mfem/interactions/dmi_bulk.hpp"

#include "context.hpp"
#include "cpu/mfem/interactions/dmi_workspace.hpp"
#include "cpu/mfem/interactions/curved_dmi.hpp"
#include "cpu/mfem/runtime/aos_field.hpp"
#include "cpu/mfem/runtime/element_parallel_policy.hpp"
#include "dmi_weak_residual.hpp"
#include "gpu/cuda/interactions/dmi/dmi_csr_operator.hpp"

#include <algorithm>
#include <cstdint>
#include <cstring>
#include <limits>
#include <vector>

#if FULLMAG_HAS_MFEM_STACK
#include <mfem.hpp>
#ifdef _OPENMP
#include <omp.h>
#endif
#endif

namespace fullmag::fem {

namespace {
#if FULLMAG_HAS_MFEM_STACK
uint64_t mix_bulk_dmi_csr_key(uint64_t seed, uint64_t value) noexcept
{
    return seed ^ (value + 0x9e3779b97f4a7c15ULL + (seed << 6u) + (seed >> 2u));
}

uint64_t double_bits_bulk_dmi_csr(double value) noexcept
{
    if (value == 0.0) {
        value = 0.0;
    }
    uint64_t bits = 0;
    std::memcpy(&bits, &value, sizeof(bits));
    return bits;
}

uint64_t compute_bulk_dmi_csr_fingerprint(
    const Context &ctx,
    const mfem::Mesh &mesh,
    const mfem::FiniteElementSpace &fes) noexcept
{
    uint64_t h = 0xbb67ae8584caa73bULL;
    h = mix_bulk_dmi_csr_key(h, static_cast<uint64_t>(mesh.GetNE()));
    h = mix_bulk_dmi_csr_key(h, static_cast<uint64_t>(mesh.GetNV()));
    h = mix_bulk_dmi_csr_key(h, static_cast<uint64_t>(fes.GetNDofs()));
    h = mix_bulk_dmi_csr_key(h, static_cast<uint64_t>(ctx.mesh.n_nodes));
    h = mix_bulk_dmi_csr_key(h, static_cast<uint64_t>(ctx.mesh.n_elements));
    h = mix_bulk_dmi_csr_key(h, static_cast<uint64_t>(ctx.dmi.bulk_enabled));
    h = mix_bulk_dmi_csr_key(h, double_bits_bulk_dmi_csr(ctx.dmi.bulk_D));
    h = mix_bulk_dmi_csr_key(h, static_cast<uint64_t>(ctx.material_fields.Dbulk_field.size()));
    for (double v : ctx.material_fields.Dbulk_field) {
        h = mix_bulk_dmi_csr_key(h, double_bits_bulk_dmi_csr(v));
    }
    h = mix_bulk_dmi_csr_key(h, static_cast<uint64_t>(ctx.mesh.magnetic_element_mask.size()));
    for (uint8_t b : ctx.mesh.magnetic_element_mask) {
        h = mix_bulk_dmi_csr_key(h, static_cast<uint64_t>(b));
    }
    h = mix_bulk_dmi_csr_key(h, static_cast<uint64_t>(ctx.mesh.periodic_reduced_node_count));
    h = mix_bulk_dmi_csr_key(h, static_cast<uint64_t>(ctx.mesh.periodic_reduced_node.size()));
    for (uint32_t r : ctx.mesh.periodic_reduced_node) {
        h = mix_bulk_dmi_csr_key(h, static_cast<uint64_t>(r));
    }
    h = mix_bulk_dmi_csr_key(h, static_cast<uint64_t>(ctx.mesh.periodic_representative_nodes.size()));
    for (uint32_t r : ctx.mesh.periodic_representative_nodes) {
        h = mix_bulk_dmi_csr_key(h, static_cast<uint64_t>(r));
    }
    if (!ctx.mesh.periodic_reduced_node.empty()) {
        h = mix_bulk_dmi_csr_key(h, static_cast<uint64_t>(ctx.integration_weights.mfem_lumped_mass.size()));
        for (double w : ctx.integration_weights.mfem_lumped_mass) {
            h = mix_bulk_dmi_csr_key(h, double_bits_bulk_dmi_csr(w));
        }
    }
    return h;
}
#endif
} // namespace

bool compute_bulk_dmi_field(
    Context &ctx,
    const std::vector<double> &m_xyz,
    std::vector<double> &h_dmi_xyz,
    double *dmi_energy,
    std::string &error)
{
    const size_t n = ctx.mesh.n_nodes;
    h_dmi_xyz.assign(n * 3u, 0.0);
    if (!ctx.dmi.bulk_enabled || (ctx.dmi.bulk_D == 0.0 && ctx.material_fields.Dbulk_field.empty())) {
        if (dmi_energy != nullptr) {
            *dmi_energy = 0.0;
        }
        return true;
    }

#if FULLMAG_HAS_MFEM_STACK
    if (!ctx.mfem_context.ready) {
        error = "MFEM context not ready for bulk DMI computation";
        return false;
    }

    auto *fes = static_cast<mfem::FiniteElementSpace *>(ctx.mfem_context.fes);
    auto *mesh = static_cast<mfem::Mesh *>(ctx.mfem_context.mesh);
    if (fes == nullptr || mesh == nullptr) {
        error = "MFEM FE space or mesh is null during bulk DMI computation";
        return false;
    }

    if (!ctx.mesh.geometry_edges.empty()) {
        return compute_curved_dmi_field(
            ctx, *mesh, *fes, true, m_xyz, h_dmi_xyz, dmi_energy, error);
    }

    const double uniform_D = ctx.dmi.bulk_D;
    const double uniform_Ms = ctx.material_fields.material.saturation_magnetisation;
    double energy = 0.0;

    auto *dmi_workspace = dmi_element_workspace(ctx);

    if (!prepare_dmi_periodic_input(ctx, m_xyz, dmi_workspace->projected_m_xyz, error)) {
        return false;
    }
    const std::vector<double> *exchange_input = &m_xyz;
    if (!ctx.mesh.periodic_reduced_node.empty()) {
        exchange_input = &dmi_workspace->projected_m_xyz;
    }

    int dmi_threads = 1;
#ifdef _OPENMP
    dmi_threads = std::max(1, ctx.cpu_threads.effective_omp_threads);
#endif

    // Cached P1 skew-symmetric CSR SpMV fast path (exact algebraic parity with
    // the MFEM weak-residual element loop, avoiding per-stage GetElementTransformation
    // and quadrature evaluation). Higher-order spaces fall through below.
    if (n > 0u &&
        static_cast<uint64_t>(n) <= std::numeric_limits<uint32_t>::max() &&
        fes->GetNDofs() == static_cast<int>(n) &&
        ctx.integration_weights.mfem_lumped_mass.size() == n) {
        auto &cache = dmi_workspace->bulk_csr_cache;
        const uint64_t fingerprint = compute_bulk_dmi_csr_fingerprint(ctx, *mesh, *fes);
        if (!cache.valid ||
            cache.mesh_ptr != mesh ||
            cache.fes_ptr != fes ||
            cache.n_nodes != static_cast<uint64_t>(n) ||
            cache.n_elements != mesh->GetNE() ||
            cache.fingerprint != fingerprint) {
            std::string csr_error;
            if (build_gpu_dmi_csr_from_mfem(ctx, true, cache.csr, csr_error)) {
                cache.valid = true;
                cache.mesh_ptr = mesh;
                cache.fes_ptr = fes;
                cache.n_nodes = static_cast<uint64_t>(n);
                cache.n_elements = mesh->GetNE();
                cache.fingerprint = fingerprint;
            } else {
                cache.valid = false;
            }
        }
        if (cache.valid) {
            const bool parallel_dmi = mfem_shared_element_evaluation_parallel_safe() &&
                mesh->GetNodes() == nullptr && dmi_threads > 1 && mesh->GetNE() >= 2000;
            dmi_workspace->element_parallel_active = parallel_dmi;
            const double *m_data = exchange_input->data();
            const bool compute_energy = (dmi_energy != nullptr);
            dmi_workspace->prepare_residual(n * 3u);
            std::vector<double> &residual_xyz = dmi_workspace->residual_xyz;
            const double *lumped_mass_ptr = ctx.integration_weights.mfem_lumped_mass.data();
            if (cache.csr.has_periodic_reduced) {
                const size_t red_rows = static_cast<size_t>(cache.csr.periodic_reduced_rows);
                auto &reduced_residual = dmi_workspace->periodic_reduced_residual;
                reduced_residual.assign(red_rows * 3u, 0.0);
                const auto &row_offsets = cache.csr.periodic_reduced_row_offsets;
                const auto &col_indices = cache.csr.periodic_reduced_col_indices;
                const auto &dx = cache.csr.periodic_reduced_dx;
                const auto &dy = cache.csr.periodic_reduced_dy;
                const auto &dz = cache.csr.periodic_reduced_dz;
                const auto &reps = ctx.mesh.periodic_representative_nodes;
#ifdef _OPENMP
#pragma omp parallel for schedule(static) reduction(+ : energy) num_threads(dmi_threads) if (parallel_dmi)
#endif
                for (size_t red = 0; red < red_rows; ++red) {
                    double rx = 0.0;
                    double ry = 0.0;
                    double rz = 0.0;
                    const uint32_t begin = row_offsets[red];
                    const uint32_t end = row_offsets[red + 1u];
                    for (uint32_t p = begin; p < end; ++p) {
                        const size_t col_base =
                            static_cast<size_t>(reps[col_indices[p]]) * 3u;
                        const double d_x = dx[p];
                        const double d_y = dy[p];
                        const double d_z = dz[p];
                        const double mjx = m_data[col_base + 0u];
                        const double mjy = m_data[col_base + 1u];
                        const double mjz = m_data[col_base + 2u];
                        rx += d_y * mjz - d_z * mjy;
                        ry += d_z * mjx - d_x * mjz;
                        rz += d_x * mjy - d_y * mjx;
                    }
                    reduced_residual[red * 3u + 0u] = rx;
                    reduced_residual[red * 3u + 1u] = ry;
                    reduced_residual[red * 3u + 2u] = rz;
                    if (compute_energy) {
                        const size_t rep_base = static_cast<size_t>(reps[red]) * 3u;
                        energy += 0.5 *
                            (m_data[rep_base + 0u] * rx +
                             m_data[rep_base + 1u] * ry +
                             m_data[rep_base + 2u] * rz);
                    }
                }
                auto &periodic_lumped_mass = dmi_workspace->periodic_lumped_mass;
                periodic_lumped_mass.resize(n);
                for (size_t node = 0; node < n; ++node) {
                    const size_t red =
                        static_cast<size_t>(ctx.mesh.periodic_reduced_node[node]);
                    residual_xyz[node * 3u + 0u] = reduced_residual[red * 3u + 0u];
                    residual_xyz[node * 3u + 1u] = reduced_residual[red * 3u + 1u];
                    residual_xyz[node * 3u + 2u] = reduced_residual[red * 3u + 2u];
                    periodic_lumped_mass[node] = cache.csr.periodic_reduced_mass[red];
                }
                lumped_mass_ptr = periodic_lumped_mass.data();
            } else {
                const auto &row_offsets = cache.csr.row_offsets;
                const auto &col_indices = cache.csr.col_indices;
                const auto &dx = cache.csr.dx;
                const auto &dy = cache.csr.dy;
                const auto &dz = cache.csr.dz;
#ifdef _OPENMP
#pragma omp parallel for schedule(static) reduction(+ : energy) num_threads(dmi_threads) if (parallel_dmi)
#endif
                for (size_t row = 0; row < n; ++row) {
                    double rx = 0.0;
                    double ry = 0.0;
                    double rz = 0.0;
                    const uint32_t begin = row_offsets[row];
                    const uint32_t end = row_offsets[row + 1u];
                    for (uint32_t p = begin; p < end; ++p) {
                        const size_t col_base =
                            static_cast<size_t>(col_indices[p]) * 3u;
                        const double d_x = dx[p];
                        const double d_y = dy[p];
                        const double d_z = dz[p];
                        const double mjx = m_data[col_base + 0u];
                        const double mjy = m_data[col_base + 1u];
                        const double mjz = m_data[col_base + 2u];
                        rx += d_y * mjz - d_z * mjy;
                        ry += d_z * mjx - d_x * mjz;
                        rz += d_x * mjy - d_y * mjx;
                    }
                    const size_t row_base = row * 3u;
                    residual_xyz[row_base + 0u] = rx;
                    residual_xyz[row_base + 1u] = ry;
                    residual_xyz[row_base + 2u] = rz;
                    if (compute_energy) {
                        energy += 0.5 *
                            (m_data[row_base + 0u] * rx +
                             m_data[row_base + 1u] * ry +
                             m_data[row_base + 2u] * rz);
                    }
                }
            }
            if (!dmi_project_lumped_field(
                    residual_xyz.data(),
                    lumped_mass_ptr,
                    ctx.material_fields.Ms_field.empty()
                        ? nullptr
                        : ctx.material_fields.Ms_field.data(),
                    static_cast<uint64_t>(n),
                    uniform_Ms,
                    h_dmi_xyz.data(),
                    error,
                    ctx.material_fields.allow_zero_ms)) {
                return false;
            }
            if (dmi_energy != nullptr) {
                *dmi_energy = energy;
            }
            return true;
        }
    }

    if (!refresh_dmi_grid_functions_from_magnetization(ctx, *exchange_input, error)) {
        return false;
    }

    auto *gf_mx = static_cast<mfem::GridFunction *>(ctx.mfem_context.gf_mx);
    auto *gf_my = static_cast<mfem::GridFunction *>(ctx.mfem_context.gf_my);
    auto *gf_mz = static_cast<mfem::GridFunction *>(ctx.mfem_context.gf_mz);
    const bool parallel_dmi = mfem_shared_element_evaluation_parallel_safe() &&
        mesh->GetNodes() == nullptr && dmi_threads > 1 && mesh->GetNE() >= 2000;
    dmi_workspace->element_parallel_active = parallel_dmi;
    dmi_workspace->prepare_thread_residuals(parallel_dmi ? dmi_threads : 1, n * 3u);
    dmi_workspace->prepare_element_evaluation(*fes, parallel_dmi ? dmi_threads : 1);

    auto accumulate_element = [&](int elem, int thread_index, double &thread_energy) {
        if (!ctx.mesh.magnetic_element_mask.empty() &&
            static_cast<size_t>(elem) < ctx.mesh.magnetic_element_mask.size() &&
            ctx.mesh.magnetic_element_mask[elem] == 0u) {
            return;
        }

        const mfem::FiniteElement *fe = dmi_workspace->element_fes[static_cast<size_t>(elem)];
        auto *T = dmi_workspace->transformations_by_thread[static_cast<size_t>(thread_index)].get();
        mesh->GetElementTransformation(elem, T);
        mfem::Array<int> &dofs =
            dmi_workspace->dofs_by_thread[static_cast<size_t>(thread_index)];
        fes->GetElementDofs(elem, dofs);
        const int local_ndof = dofs.Size();
        dmi_workspace->prepare_thread_local(thread_index, local_ndof);

        mfem::Vector &mx_elem =
            dmi_workspace->mx_elem_by_thread[static_cast<size_t>(thread_index)];
        mfem::Vector &my_elem =
            dmi_workspace->my_elem_by_thread[static_cast<size_t>(thread_index)];
        mfem::Vector &mz_elem =
            dmi_workspace->mz_elem_by_thread[static_cast<size_t>(thread_index)];
        for (int i = 0; i < local_ndof; ++i) {
            const int gdof = dofs[i] >= 0 ? dofs[i] : -1 - dofs[i];
            const double sign = dofs[i] >= 0 ? 1.0 : -1.0;
            mx_elem(i) = sign * (*gf_mx)(gdof);
            my_elem(i) = sign * (*gf_my)(gdof);
            mz_elem(i) = sign * (*gf_mz)(gdof);
        }

        double elem_D = 0.0;
        if (!ctx.material_fields.Dbulk_field.empty()) {
            for (int i = 0; i < local_ndof; ++i) {
                const int gdof = dofs[i] >= 0 ? dofs[i] : -1 - dofs[i];
                elem_D += ctx.material_fields.Dbulk_field[gdof];
            }
            elem_D /= static_cast<double>(local_ndof);
        } else {
            elem_D = uniform_D;
        }

        const mfem::IntegrationRule &ir =
            *dmi_workspace->element_rules[static_cast<size_t>(elem)];

        for (int q = 0; q < ir.GetNPoints(); ++q) {
            const mfem::IntegrationPoint &ip = ir.IntPoint(q);
            T->SetIntPoint(&ip);
            const double w = ip.weight * T->Weight();

            mfem::DenseMatrix &dshape =
                dmi_workspace->dshape_by_thread[static_cast<size_t>(thread_index)];
            fe->CalcPhysDShape(*T, dshape);

            double dmx_dx = 0.0, dmx_dy = 0.0, dmx_dz = 0.0;
            double dmy_dx = 0.0, dmy_dy = 0.0, dmy_dz = 0.0;
            double dmz_dx = 0.0, dmz_dy = 0.0, dmz_dz = 0.0;
            for (int i = 0; i < local_ndof; ++i) {
                dmx_dx += mx_elem(i) * dshape(i, 0);
                dmx_dy += mx_elem(i) * dshape(i, 1);
                dmx_dz += mx_elem(i) * dshape(i, 2);
                dmy_dx += my_elem(i) * dshape(i, 0);
                dmy_dy += my_elem(i) * dshape(i, 1);
                dmy_dz += my_elem(i) * dshape(i, 2);
                dmz_dx += mz_elem(i) * dshape(i, 0);
                dmz_dy += mz_elem(i) * dshape(i, 1);
                dmz_dz += mz_elem(i) * dshape(i, 2);
            }

            const double curl_x = dmz_dy - dmy_dz;
            const double curl_y = dmx_dz - dmz_dx;
            const double curl_z = dmy_dx - dmx_dy;

            mfem::Vector &shape =
                dmi_workspace->shape_by_thread[static_cast<size_t>(thread_index)];
            fe->CalcShape(ip, shape);
            double m_q[3] = {};
            for (int i = 0; i < local_ndof; ++i) {
                m_q[0] += mx_elem(i) * shape(i);
                m_q[1] += my_elem(i) * shape(i);
                m_q[2] += mz_elem(i) * shape(i);
            }
            std::vector<double> &thread_residual =
                dmi_workspace->residual_xyz_by_thread[static_cast<size_t>(thread_index)];
            for (int i = 0; i < local_ndof; ++i) {
                const int gdof = dofs[i] >= 0 ? dofs[i] : -1 - dofs[i];
                if (gdof < 0 || static_cast<uint32_t>(gdof) >= ctx.mesh.n_nodes) {
                    continue;
                }
                const double sign = dofs[i] >= 0 ? 1.0 : -1.0;
                DmiElementData data{};
                data.m_q[0] = m_q[0];
                data.m_q[1] = m_q[1];
                data.m_q[2] = m_q[2];
                data.shape = sign * shape(i);
                data.weight = w;
                data.grad_m[0][0] = dmx_dx;
                data.grad_m[0][1] = dmx_dy;
                data.grad_m[0][2] = dmx_dz;
                data.grad_m[1][0] = dmy_dx;
                data.grad_m[1][1] = dmy_dy;
                data.grad_m[1][2] = dmy_dz;
                data.grad_m[2][0] = dmz_dx;
                data.grad_m[2][1] = dmz_dy;
                data.grad_m[2][2] = dmz_dz;
                for (int dir = 0; dir < 3; ++dir) {
                    data.grad_shape[dir] = sign * dshape(i, dir);
                }
                dmi_accumulate_bulk_residual(
                    data,
                    elem_D,
                    &thread_residual[static_cast<size_t>(gdof) * 3u]);
            }

            if (dmi_energy != nullptr) {
                thread_energy +=
                    elem_D * (m_q[0] * curl_x + m_q[1] * curl_y + m_q[2] * curl_z) * w;
            }
        }
    };

#ifdef _OPENMP
    if (parallel_dmi) {
#pragma omp parallel num_threads(dmi_threads)
        {
            const int thread_index = omp_get_thread_num();
            double thread_energy = 0.0;
#pragma omp for schedule(static)
            for (int elem = 0; elem < mesh->GetNE(); ++elem) {
                accumulate_element(elem, thread_index, thread_energy);
            }
#pragma omp atomic
            energy += thread_energy;
        }
    } else
#endif
    {
        double thread_energy = 0.0;
        for (int elem = 0; elem < mesh->GetNE(); ++elem) {
            accumulate_element(elem, 0, thread_energy);
        }
        energy += thread_energy;
    }
    dmi_workspace->reduce_thread_residuals(n * 3u);
    std::vector<double> &residual_xyz = dmi_workspace->residual_xyz;

    if (ctx.integration_weights.mfem_lumped_mass.size() != n) {
        error = "MFEM lumped mass is unavailable for bulk DMI weak-residual projection";
        return false;
    }
    const double *lumped_mass_ptr = ctx.integration_weights.mfem_lumped_mass.data();
    if (!ctx.mesh.periodic_reduced_node.empty()) {
        if (!accumulate_dmi_periodic_residual_and_mass(
                ctx, residual_xyz, *dmi_workspace, error)) {
            return false;
        }
        lumped_mass_ptr = dmi_workspace->periodic_lumped_mass.data();
    }
    if (!dmi_project_lumped_field(
            residual_xyz.data(),
            lumped_mass_ptr,
            ctx.material_fields.Ms_field.empty() ? nullptr : ctx.material_fields.Ms_field.data(),
            static_cast<uint64_t>(n),
            uniform_Ms,
            h_dmi_xyz.data(),
            error,
            ctx.material_fields.allow_zero_ms)) {
        return false;
    }

    if (dmi_energy != nullptr) {
        *dmi_energy = energy;
    }
    return true;
#else
    (void) m_xyz;
    error = "Bulk DMI computation requires MFEM stack";
    return false;
#endif
}

} // namespace fullmag::fem
