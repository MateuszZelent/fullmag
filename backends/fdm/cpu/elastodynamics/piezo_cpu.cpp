/*
 * piezo_cpu.cpp — Coupled 2D/3D Piezoelectricity & IDT Electrodes for the
 * Native CPU HPC Elastodynamics Backend (`fdm_cpu_native_hpc`, Track B1 / Gate G12).
 *
 * Uses the exact same 8-octant finite-volume permittivity quadrature, harmonic
 * interface weighting, outer half-cell Dirichlet/Floating/IDT enforcement, and
 * cell-local OpenCircuit Schur complement as the Rust FDM reference (`piezo.rs`),
 * CUDA GPU backend (`piezo_gpu.cu`), and 3D Harmonic Balance solver so CPU/GPU
 * parity holds to < 1e-12.
 *
 * Pre-factorizes the SPD electrostatic matrix K_{phi,phi} ONCE during setup via
 * Intel oneMKL PARDISO (`mtype = 2`, GNU OpenMP threading, ZERO libiomp5), with
 * a strictly deterministic SSOR-PCG fallback when MKL is disabled or PCG policy is
 * explicitly requested.
 */

#include "elastodynamics_cpu.hpp"
#include "../../core/piezo_common.hpp"

#include <algorithm>
#include <cmath>
#include <cstdint>
#include <limits>
#include <map>
#include <queue>
#include <sstream>
#include <string>
#include <vector>

#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
#include <omp.h>
#endif

namespace fullmag {
namespace fdm {
namespace cpu {

namespace {

void spmv_kpp_cpu(
    const CpuPiezoWorkspace &pz,
    const double *x,
    double *y)
{
    const uint32_t n = pz.n_dof;
#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
    #pragma omp parallel for schedule(static)
#endif
    for (uint32_t r = 0; r < n; ++r) {
        double acc = 0.0;
        const int64_t beg = pz.full_ia[r];
        const int64_t end = pz.full_ia[r + 1u];
        for (int64_t p = beg; p < end; ++p) {
            acc += pz.full_vals[static_cast<size_t>(p)] * x[pz.full_ja[static_cast<size_t>(p)]];
        }
        y[r] = acc;
    }
}

void apply_ssor_precond_cpu(
    const CpuPiezoWorkspace &pz,
    const double *r_in,
    double *z_out)
{
    const uint32_t n = pz.n_dof;
    for (uint32_t i = 0; i < n; ++i) {
        double s = r_in[i];
        const int64_t beg = pz.full_ia[i];
        const int64_t end = pz.full_ia[i + 1u];
        for (int64_t p = beg; p < end; ++p) {
            const uint32_t c = static_cast<uint32_t>(pz.full_ja[static_cast<size_t>(p)]);
            if (c < i) s -= pz.full_vals[static_cast<size_t>(p)] * z_out[c];
        }
        z_out[i] = s * pz.diag_inv[i];
    }
    for (int64_t i = static_cast<int64_t>(n) - 1; i >= 0; --i) {
        const uint32_t iu = static_cast<uint32_t>(i);
        double s = 0.0;
        const int64_t beg = pz.full_ia[iu];
        const int64_t end = pz.full_ia[iu + 1u];
        for (int64_t p = beg; p < end; ++p) {
            const uint32_t c = static_cast<uint32_t>(pz.full_ja[static_cast<size_t>(p)]);
            if (c > iu) s += pz.full_vals[static_cast<size_t>(p)] * z_out[c];
        }
        z_out[iu] -= s * pz.diag_inv[iu];
    }
}

bool solve_kpp_ssor_pcg_cpu(
    CpuPiezoWorkspace &pz,
    const double *rhs,
    double *sol,
    double &out_rel_res,
    std::string &err_out)
{
    const uint32_t n = pz.n_dof;
    out_rel_res = 0.0;
    if (n == 0u) return true;

    const double rhs_norm = std::sqrt(std::max(deterministic_tree_dot_f64(rhs, rhs, n), 0.0));
    if (!std::isfinite(rhs_norm)) {
        err_out = "cpu_hpc_piezo: non-finite electrostatic RHS";
        return false;
    }
    if (rhs_norm == 0.0) {
        std::fill(sol, sol + n, 0.0);
        return true;
    }

    auto &r = pz.pcg_r;
    auto &z = pz.pcg_z;
    auto &p = pz.pcg_p;
    auto &ap = pz.pcg_ap;

    std::fill(sol, sol + n, 0.0);
    for (uint32_t i = 0; i < n; ++i) r[i] = rhs[i];
    apply_ssor_precond_cpu(pz, r.data(), z.data());
    p = z;
    double rz = deterministic_tree_dot_f64(r.data(), z.data(), n);

    const double tol = std::min(pz.gauss_rel_tol > 0.0 ? pz.gauss_rel_tol : 1.0e-12, 1.0e-13);
    const double abs_tol = pz.gauss_abs_tol > 0.0 ? pz.gauss_abs_tol : 1.0e-15;
    const uint32_t max_iters = std::max<uint32_t>(4u * n + 256u, 2000u);
    double rel_res = 1.0;

    for (uint32_t it = 0; it < max_iters; ++it) {
        spmv_kpp_cpu(pz, p.data(), ap.data());
        const double pap = deterministic_tree_dot_f64(p.data(), ap.data(), n);
        if (!std::isfinite(pap) || pap <= 1.0e-300) break;
        const double alpha = rz / pap;
        for (uint32_t i = 0; i < n; ++i) {
            sol[i] += alpha * p[i];
            r[i] -= alpha * ap[i];
        }
        const double r_norm = std::sqrt(std::max(deterministic_tree_dot_f64(r.data(), r.data(), n), 0.0));
        rel_res = r_norm / std::max(rhs_norm, 1.0e-30);
        if (rel_res <= tol || r_norm <= abs_tol) break;
        apply_ssor_precond_cpu(pz, r.data(), z.data());
        const double rz_new = deterministic_tree_dot_f64(r.data(), z.data(), n);
        if (!std::isfinite(rz_new) || rz_new <= 0.0) break;
        const double beta = rz_new / std::max(rz, 1.0e-300);
        for (uint32_t i = 0; i < n; ++i) p[i] = z[i] + beta * p[i];
        rz = rz_new;
    }

    /* True unpreconditioned residual verification */
    spmv_kpp_cpu(pz, sol, ap.data());
    for (uint32_t i = 0; i < n; ++i) r[i] = rhs[i] - ap[i];
    const double true_r = std::sqrt(std::max(deterministic_tree_dot_f64(r.data(), r.data(), n), 0.0));
    out_rel_res = true_r / std::max(rhs_norm, 1.0e-30);
    if (!std::isfinite(out_rel_res) || out_rel_res > std::max(pz.gauss_rel_tol, 1.0e-9)) {
        std::ostringstream oss;
        oss << "cpu_hpc_piezo: SSOR-PCG Gauss solve failed to converge (rel_res=" << out_rel_res << ")";
        err_out = oss.str();
        return false;
    }
    return true;
}

bool solve_kpp_cpu(
    CpuPiezoWorkspace &pz,
    const double *rhs,
    double *sol,
    double &out_rel_res,
    std::string &err_out)
{
    const uint32_t n = pz.n_dof;
    out_rel_res = 0.0;
    if (n == 0u) return true;

    const double rhs_norm = std::sqrt(std::max(deterministic_tree_dot_f64(rhs, rhs, n), 0.0));
    if (!std::isfinite(rhs_norm)) {
        err_out = "cpu_hpc_piezo: non-finite electrostatic RHS";
        return false;
    }
    if (rhs_norm == 0.0) {
        std::fill(sol, sol + n, 0.0);
        return true;
    }

    if (pz.use_pardiso && pz.gauss_pardiso && pz.gauss_pardiso->is_initialized()) {
        if (!pz.gauss_pardiso->solve_csr(rhs, sol, err_out)) {
            return false;
        }
        spmv_kpp_cpu(pz, sol, pz.pcg_ap.data());
        for (uint32_t i = 0; i < n; ++i) pz.pcg_r[i] = rhs[i] - pz.pcg_ap[i];
        double r_norm = std::sqrt(std::max(
            deterministic_tree_dot_f64(pz.pcg_r.data(), pz.pcg_r.data(), n), 0.0));
        out_rel_res = r_norm / std::max(rhs_norm, 1.0e-30);

        /* Up to 2 steps of iterative refinement for machine-precision (< 1e-14) Gauss residual */
        for (int ref = 0; ref < 2 && out_rel_res > 1.0e-13; ++ref) {
            if (!pz.gauss_pardiso->solve_csr(pz.pcg_r.data(), pz.pcg_z.data(), err_out)) {
                return false;
            }
            for (uint32_t i = 0; i < n; ++i) sol[i] += pz.pcg_z[i];
            spmv_kpp_cpu(pz, sol, pz.pcg_ap.data());
            for (uint32_t i = 0; i < n; ++i) pz.pcg_r[i] = rhs[i] - pz.pcg_ap[i];
            r_norm = std::sqrt(std::max(
                deterministic_tree_dot_f64(pz.pcg_r.data(), pz.pcg_r.data(), n), 0.0));
            out_rel_res = r_norm / std::max(rhs_norm, 1.0e-30);
        }
        return std::isfinite(out_rel_res);
    }

    return solve_kpp_ssor_pcg_cpu(pz, rhs, sol, out_rel_res, err_out);
}

void assemble_rhs_phi_cpu(
    const CpuHpcWorkspace &ws,
    const double *cell_eps_voigt,
    const std::vector<double> &bc_voltages,
    bool homogeneous,
    std::vector<double> &rhs_out)
{
    const auto &pz = ws.piezo;
    rhs_out.assign(pz.n_dof, 0.0);
    if (!homogeneous) {
        for (uint32_t e = 0; e < pz.n_float; ++e) {
            rhs_out[pz.n_pcell + e] += pz.floating_charges[e];
        }
    }
    const double vc = ws.vc;
    for (const auto &cd : pz.cells) {
        const double *eps = (cell_eps_voigt != nullptr) ? &cell_eps_voigt[6u * cd.cell_idx] : nullptr;
        if (!homogeneous) {
            const double rho_f = pz.materials[cd.mat_id].free_charge_density;
            if (rho_f != 0.0) rhs_out[cd.phi_dof] += vc * rho_f;
        }
        double g_dir[6] = {0.0, 0.0, 0.0, 0.0, 0.0, 0.0};
        if (!homogeneous) {
            for (uint8_t a = 0; a < cd.k_count; ++a) {
                const uint8_t s = cd.k_slots[a];
                if (cd.slot_kind[s] == piezo_common::kSlotDirichlet &&
                    cd.slot_bc_idx[s] >= 0 && cd.slot_bc_weight[s] != 0.0) {
                    g_dir[s] = cd.slot_dir_scale[s] * cd.slot_bc_weight[s] *
                               bc_voltages[static_cast<size_t>(cd.slot_bc_idx[s])];
                }
            }
        }
        for (uint8_t a = 0; a < cd.k_count; ++a) {
            const uint8_t sa = cd.k_slots[a];
            double flux = 0.0;
            if (eps != nullptr) {
                for (int i = 0; i < 6; ++i) flux += cd.p_tilde[sa][i] * eps[i];
            }
            if (!homogeneous) {
                for (uint8_t b = 0; b < cd.k_count; ++b) {
                    const uint8_t sb = cd.k_slots[b];
                    if (g_dir[sb] != 0.0) flux -= cd.e_tilde[sa][sb] * g_dir[sb];
                }
            }
            const double contrib = vc * flux;
            if (contrib != 0.0) {
                if (cd.slot_d0[sa] >= 0) {
                    rhs_out[static_cast<size_t>(cd.slot_d0[sa])] += cd.slot_w0[sa] * contrib;
                }
                if (cd.slot_d1[sa] >= 0) {
                    rhs_out[static_cast<size_t>(cd.slot_d1[sa])] += cd.slot_w1[sa] * contrib;
                }
            }
        }
    }
    for (uint32_t d = 0; d < pz.n_dof; ++d) {
        if (pz.is_gauge_pinned[d] != 0u) rhs_out[d] = 0.0;
    }
}

} // namespace

bool cpu_hpc_set_piezo(
    CpuHpcWorkspace &ws,
    const fullmag_fdm_piezo_desc_v1 &desc,
    std::string &err_out)
{
    if (desc.abi_version != FULLMAG_FDM_PIEZOELECTRIC_ABI_V1) {
        err_out = "cpu_hpc_set_piezo: unsupported abi_version";
        return false;
    }
    if (desc.struct_size < sizeof(fullmag_fdm_piezo_desc_v1)) {
        err_out = "cpu_hpc_set_piezo: struct_size too small";
        return false;
    }
    if (desc.material_count > 0u && desc.materials == nullptr) {
        err_out = "cpu_hpc_set_piezo: materials pointer is null";
        return false;
    }
    if (desc.electric_bc_count > 0u && desc.electric_bcs == nullptr) {
        err_out = "cpu_hpc_set_piezo: electric_bcs pointer is null";
        return false;
    }
    if (desc.env_table_len > 0u && (desc.env_times_s == nullptr || desc.env_values == nullptr)) {
        err_out = "cpu_hpc_set_piezo: env table pointers are null";
        return false;
    }
    if (ws.materials.size() < static_cast<size_t>(desc.material_count) + 1u) {
        err_out = "cpu_hpc_set_piezo: material_count exceeds initialized elastic materials";
        return false;
    }

    CpuPiezoWorkspace pz{};
    pz.gauss_solver_policy = desc.gauss_solver_policy;
    pz.gauss_rel_tol = (std::isfinite(desc.gauss_rel_tol) && desc.gauss_rel_tol > 0.0)
        ? desc.gauss_rel_tol : 1.0e-12;
    pz.gauss_abs_tol = (std::isfinite(desc.gauss_abs_tol) && desc.gauss_abs_tol > 0.0)
        ? desc.gauss_abs_tol : 1.0e-15;
    pz.materials.resize(ws.materials.size());

    bool any_active_mat = false;
    for (uint32_t m = 0; m < desc.material_count; ++m) {
        const auto &src = desc.materials[m];
        auto &dst = pz.materials[static_cast<size_t>(m) + 1u];
        if (src.piezo_active == 0u) {
            dst.active = 0u;
            continue;
        }
        for (int k = 0; k < 18; ++k) {
            if (!std::isfinite(src.e_voigt_lab_c_m2[k])) {
                err_out = "cpu_hpc_set_piezo: non-finite entry in e_voigt_lab_c_m2";
                return false;
            }
            dst.e_voigt[k] = src.e_voigt_lab_c_m2[k];
        }
        if (!std::isfinite(src.free_charge_density_c_m3)) {
            err_out = "cpu_hpc_set_piezo: non-finite free_charge_density_c_m3";
            return false;
        }
        piezo_common::unpack_eps_s_upper(src.epsilon_s_lab_upper, dst.eps_s);
        if (!piezo_common::is_spd_3x3(dst.eps_s)) {
            err_out = "cpu_hpc_set_piezo: clamped permittivity epsilon^S must be strictly SPD";
            return false;
        }
        dst.free_charge_density = src.free_charge_density_c_m3;
        dst.active = 1u;
        any_active_mat = true;
    }

    if (!any_active_mat) {
        ws.piezo = CpuPiezoWorkspace{};
        return true;
    }

    /* Copy envelope tables & BCs */
    if (desc.env_table_len > 0u) {
        pz.env_times.assign(desc.env_times_s, desc.env_times_s + desc.env_table_len);
        pz.env_values.assign(desc.env_values, desc.env_values + desc.env_table_len);
    }
    pz.n_float = desc.floating_electrode_count;
    pz.floating_charges.assign(pz.n_float, 0.0);
    pz.bcs.reserve(desc.electric_bc_count);
    for (uint32_t bi = 0; bi < desc.electric_bc_count; ++bi) {
        const auto &bc = desc.electric_bcs[bi];
        if (bc.kind > FULLMAG_FDM_ELECTRIC_BC_VACUUM_HALFSPACE) {
            err_out = "cpu_hpc_set_piezo: unknown electric BC kind";
            return false;
        }
        if (bc.env_table_count > 0u &&
            static_cast<uint64_t>(bc.env_table_offset) + static_cast<uint64_t>(bc.env_table_count) >
                desc.env_table_len) {
            err_out = "cpu_hpc_set_piezo: electric BC envelope table slice out of bounds";
            return false;
        }
        if (bc.kind == FULLMAG_FDM_ELECTRIC_BC_FLOATING_ELECTRODE) {
            if (bc.electrode_index >= pz.n_float) {
                err_out = "cpu_hpc_set_piezo: floating electrode_index out of range";
                return false;
            }
            if (!std::isfinite(bc.total_charge_c)) {
                err_out = "cpu_hpc_set_piezo: non-finite floating electrode total_charge_c";
                return false;
            }
            pz.floating_charges[bc.electrode_index] += bc.total_charge_c;
        }
        pz.bcs.push_back(bc);
    }

    /* Map active piezo cells -> contiguous DOF indices 0..n_pcell-1 */
    const uint64_t nc = ws.n_cells;
    pz.cell_to_phi_dof.assign(nc, -1);
    std::vector<uint64_t> piezo_cell_indices;
    piezo_cell_indices.reserve(nc);
    for (uint64_t c = 0; c < nc; ++c) {
        const uint16_t mid = ws.material_id_mask[c];
        if (mid > 0u && mid < pz.materials.size() && pz.materials[mid].active != 0u) {
            pz.cell_to_phi_dof[c] = static_cast<int32_t>(piezo_cell_indices.size());
            piezo_cell_indices.push_back(c);
        }
    }
    pz.n_pcell = static_cast<uint32_t>(piezo_cell_indices.size());
    if (pz.n_pcell == 0u) {
        err_out = "cpu_hpc_set_piezo: piezo_no_active_cells on mechanical grid";
        return false;
    }
    pz.n_dof = pz.n_pcell + pz.n_float;

    std::vector<uint64_t> floating_face_counts(pz.n_float, 0u);
    pz.cells.resize(pz.n_pcell);

    const uint32_t nx = ws.nx, ny = ws.ny, nz = ws.nz;
    const double cell_m[3] = {ws.dx, ws.dy, ws.dz};

    for (uint32_t pd = 0; pd < pz.n_pcell; ++pd) {
        const uint64_t c = piezo_cell_indices[pd];
        const uint32_t ix = static_cast<uint32_t>(c % nx);
        const uint32_t iy = static_cast<uint32_t>((c / nx) % ny);
        const uint32_t iz = static_cast<uint32_t>(c / (static_cast<uint64_t>(nx) * ny));
        const uint16_t mid = ws.material_id_mask[c];
        const auto &pmat = pz.materials[mid];
        const double cell_pos[3] = {
            ws.origin[0] + (static_cast<double>(ix) + 0.5) * ws.dx,
            ws.origin[1] + (static_cast<double>(iy) + 0.5) * ws.dy,
            ws.origin[2] + (static_cast<double>(iz) + 0.5) * ws.dz,
        };

        auto &cd = pz.cells[pd];
        cd.cell_idx = c;
        cd.phi_dof = pd;
        cd.mat_id = mid;

        for (int slot = 0; slot < 6; ++slot) {
            const int axis = slot / 2;
            const bool is_plus = ((slot & 1) == 1);
            const double outward_sign = is_plus ? 1.0 : -1.0;
            const double h_a = cell_m[axis];
            const double inv_h = 1.0 / h_a;

            int64_t nb_c = -1;
            if (axis == 0) {
                if (!is_plus) {
                    if (ix > 0u) nb_c = static_cast<int64_t>(c - 1u);
                    else if (ws.periodic[0]) nb_c = static_cast<int64_t>(c + (nx - 1u));
                } else {
                    if (ix + 1u < nx) nb_c = static_cast<int64_t>(c + 1u);
                    else if (ws.periodic[0]) nb_c = static_cast<int64_t>(c - (nx - 1u));
                }
            } else if (axis == 1) {
                const uint64_t sy = nx;
                if (!is_plus) {
                    if (iy > 0u) nb_c = static_cast<int64_t>(c - sy);
                    else if (ws.periodic[1]) nb_c = static_cast<int64_t>(c + (ny - 1u) * sy);
                } else {
                    if (iy + 1u < ny) nb_c = static_cast<int64_t>(c + sy);
                    else if (ws.periodic[1]) nb_c = static_cast<int64_t>(c - (ny - 1u) * sy);
                }
            } else {
                const uint64_t sz = static_cast<uint64_t>(nx) * ny;
                if (!is_plus) {
                    if (iz > 0u) nb_c = static_cast<int64_t>(c - sz);
                    else if (ws.periodic[2]) nb_c = static_cast<int64_t>(c + (nz - 1u) * sz);
                } else {
                    if (iz + 1u < nz) nb_c = static_cast<int64_t>(c + sz);
                    else if (ws.periodic[2]) nb_c = static_cast<int64_t>(c - (nz - 1u) * sz);
                }
            }

            if (nb_c >= 0 && pz.cell_to_phi_dof[static_cast<size_t>(nb_c)] >= 0) {
                const int32_t nb_dof = pz.cell_to_phi_dof[static_cast<size_t>(nb_c)];
                const uint16_t nb_mid = ws.material_id_mask[static_cast<size_t>(nb_c)];
                const double e_self = pmat.eps_s[axis][axis];
                const double e_nb = pz.materials[nb_mid].eps_s[axis][axis];
                const double w_side = (2.0 * e_nb) / (e_self + e_nb);
                cd.slot_kind[slot] = piezo_common::kSlotInterior;
                cd.slot_d0[slot] = static_cast<int32_t>(pd);
                cd.slot_w0[slot] = -outward_sign * w_side * inv_h;
                cd.slot_d1[slot] = nb_dof;
                cd.slot_w1[slot] = outward_sign * w_side * inv_h;
                continue;
            }

            /* Piezo boundary face (domain exterior or piezo-to-non-piezo interface) */
            double fpos[3] = {cell_pos[0], cell_pos[1], cell_pos[2]};
            fpos[axis] += 0.5 * outward_sign * h_a;

            uint8_t kind = piezo_common::kSlotOpenCircuit;
            int32_t matched_bc_idx = -1;
            double matched_weight = 0.0;
            int32_t matched_elec_dof = -1;

            for (uint32_t bi = 0; bi < pz.bcs.size(); ++bi) {
                const auto &bc = pz.bcs[bi];
                if (bc.face_mask != 0u && ((bc.face_mask & (1u << slot)) == 0u)) {
                    continue;
                }
                if (bc.material_id != UINT32_MAX && (bc.material_id + 1u) != static_cast<uint32_t>(mid)) {
                    continue;
                }
                if (bc.kind == FULLMAG_FDM_ELECTRIC_BC_OPEN_CIRCUIT) {
                    kind = piezo_common::kSlotOpenCircuit;
                    matched_bc_idx = -1;
                    matched_weight = 0.0;
                    matched_elec_dof = -1;
                } else if (bc.kind == FULLMAG_FDM_ELECTRIC_BC_GROUNDED) {
                    kind = piezo_common::kSlotDirichlet;
                    matched_bc_idx = -1;
                    matched_weight = 0.0;
                    matched_elec_dof = -1;
                } else if (bc.kind == FULLMAG_FDM_ELECTRIC_BC_DIRICHLET_POTENTIAL) {
                    kind = piezo_common::kSlotDirichlet;
                    matched_bc_idx = static_cast<int32_t>(bi);
                    matched_weight = 1.0;
                    matched_elec_dof = -1;
                } else if (bc.kind == FULLMAG_FDM_ELECTRIC_BC_FLOATING_ELECTRODE) {
                    kind = piezo_common::kSlotFloating;
                    matched_bc_idx = -1;
                    matched_weight = 0.0;
                    matched_elec_dof = static_cast<int32_t>(pz.n_pcell + bc.electrode_index);
                } else if (bc.kind == FULLMAG_FDM_ELECTRIC_BC_IDT_VOLTAGE) {
                    double fw = 0.0;
                    if (piezo_common::eval_idt_finger_weight(
                            fpos, axis, bc.center_m, bc.direction_unit, bc.pitch_m,
                            bc.finger_pairs, bc.metallization_ratio, bc.aperture_m,
                            bc.bipolar, fw)) {
                        kind = piezo_common::kSlotDirichlet;
                        matched_bc_idx = static_cast<int32_t>(bi);
                        matched_weight = fw;
                        matched_elec_dof = -1;
                    }
                }
            }

            cd.slot_kind[slot] = kind;
            cd.slot_bc_idx[slot] = matched_bc_idx;
            cd.slot_bc_weight[slot] = matched_weight;
            if (kind == piezo_common::kSlotDirichlet) {
                cd.slot_d0[slot] = static_cast<int32_t>(pd);
                cd.slot_w0[slot] = -2.0 * outward_sign * inv_h;
                cd.slot_dir_scale[slot] = 2.0 * outward_sign * inv_h;
            } else if (kind == piezo_common::kSlotFloating && matched_elec_dof >= 0) {
                floating_face_counts[static_cast<size_t>(matched_elec_dof - static_cast<int32_t>(pz.n_pcell))] += 1u;
                cd.slot_d0[slot] = static_cast<int32_t>(pd);
                cd.slot_w0[slot] = -2.0 * outward_sign * inv_h;
                cd.slot_d1[slot] = matched_elec_dof;
                cd.slot_w1[slot] = 2.0 * outward_sign * inv_h;
            }
        }

        if (!piezo_common::build_cell_piezo_schur(
                pmat.e_voigt, pmat.eps_s, cd.slot_kind,
                cd.k_count, cd.k_slots, cd.oc_count, cd.oc_slots,
                cd.e6, cd.e_tilde, cd.p_tilde, cd.c_oc, cd.oc_from_k, cd.oc_from_eps)) {
            err_out = "cpu_hpc_set_piezo: singular cell-local OpenCircuit permittivity subblock";
            return false;
        }
    }

    /* Assemble sparse symmetric K_{phi,phi} and discover connected components for gauge pinning */
    std::vector<std::map<uint32_t, double>> rows(pz.n_dof);
    std::vector<uint8_t> dof_has_dirichlet(pz.n_dof, 0u);
    const double vc = ws.vc;

    for (const auto &cd : pz.cells) {
        for (uint8_t a = 0; a < cd.k_count; ++a) {
            const uint8_t sa = cd.k_slots[a];
            if (cd.slot_kind[sa] == piezo_common::kSlotDirichlet) {
                dof_has_dirichlet[cd.phi_dof] = 1u;
            }
            const int32_t da[2] = {cd.slot_d0[sa], cd.slot_d1[sa]};
            const double wa[2] = {cd.slot_w0[sa], cd.slot_w1[sa]};
            for (uint8_t b = 0; b < cd.k_count; ++b) {
                const uint8_t sb = cd.k_slots[b];
                const double coeff = vc * cd.e_tilde[sa][sb];
                if (coeff == 0.0) continue;
                const int32_t db[2] = {cd.slot_d0[sb], cd.slot_d1[sb]};
                const double wb[2] = {cd.slot_w0[sb], cd.slot_w1[sb]};
                for (int ia = 0; ia < 2; ++ia) {
                    if (da[ia] < 0 || wa[ia] == 0.0) continue;
                    const uint32_t r = static_cast<uint32_t>(da[ia]);
                    for (int ib = 0; ib < 2; ++ib) {
                        if (db[ib] < 0 || wb[ib] == 0.0) continue;
                        const uint32_t col = static_cast<uint32_t>(db[ib]);
                        rows[r][col] += coeff * wa[ia] * wb[ib];
                    }
                }
            }
        }
    }

    pz.is_gauge_pinned.assign(pz.n_dof, 0u);
    std::vector<int32_t> comp_id(pz.n_dof, -1);
    for (uint32_t e = 0; e < pz.n_float; ++e) {
        if (floating_face_counts[e] == 0u) {
            if (std::fabs(pz.floating_charges[e]) > 1.0e-24) {
                err_out = "cpu_hpc_set_piezo: FloatingElectrode has zero piezo faces but non-zero total_charge_c";
                return false;
            }
            pz.is_gauge_pinned[pz.n_pcell + e] = 1u;
            comp_id[pz.n_pcell + e] = -2;
        }
    }

    int32_t next_comp = 0;
    for (uint32_t start = 0; start < pz.n_dof; ++start) {
        if (comp_id[start] != -1) continue;
        std::queue<uint32_t> q;
        q.push(start);
        comp_id[start] = next_comp;
        bool pinned = (dof_has_dirichlet[start] != 0u);
        uint32_t min_dof = start;
        while (!q.empty()) {
            const uint32_t u = q.front();
            q.pop();
            if (dof_has_dirichlet[u] != 0u) pinned = true;
            if (u < min_dof) min_dof = u;
            for (const auto &kv : rows[u]) {
                const uint32_t v = kv.first;
                if (comp_id[v] == -1) {
                    comp_id[v] = next_comp;
                    q.push(v);
                }
            }
        }
        if (!pinned) pz.is_gauge_pinned[min_dof] = 1u;
        ++next_comp;
    }

    for (uint32_t r = 0; r < pz.n_dof; ++r) {
        if (pz.is_gauge_pinned[r] != 0u) {
            rows[r].clear();
            rows[r][r] = 1.0;
        } else {
            for (auto it = rows[r].begin(); it != rows[r].end(); ) {
                if (pz.is_gauge_pinned[it->first] != 0u) it = rows[r].erase(it);
                else ++it;
            }
            if (rows[r].find(r) == rows[r].end()) rows[r][r] = 0.0;
        }
    }

    /* Build full CSR (for SpMV / residual / PCG) and upper-triangle CSR (for MKL PARDISO mtype=2) */
    pz.full_ia.assign(static_cast<size_t>(pz.n_dof) + 1u, 0);
    pz.diag_inv.assign(pz.n_dof, 0.0);
    std::vector<int64_t> up_ia(static_cast<size_t>(pz.n_dof) + 1u, 0);
    std::vector<int64_t> up_ja;
    std::vector<double> up_vals;
    size_t est_nnz = 0;
    for (uint32_t r = 0; r < pz.n_dof; ++r) est_nnz += rows[r].size();
    pz.full_ja.reserve(est_nnz);
    pz.full_vals.reserve(est_nnz);
    up_ja.reserve(est_nnz / 2u + pz.n_dof);
    up_vals.reserve(est_nnz / 2u + pz.n_dof);

    for (uint32_t r = 0; r < pz.n_dof; ++r) {
        pz.full_ia[r] = static_cast<int64_t>(pz.full_ja.size());
        up_ia[r] = static_cast<int64_t>(up_ja.size());
        for (const auto &kv : rows[r]) {
            const uint32_t c = kv.first;
            const double v = kv.second;
            if (c == r || v != 0.0) {
                pz.full_ja.push_back(static_cast<int64_t>(c));
                pz.full_vals.push_back(v);
                if (c == r && v > 1.0e-300) pz.diag_inv[r] = 1.0 / v;
                if (c >= r) {
                    up_ja.push_back(static_cast<int64_t>(c));
                    up_vals.push_back(v);
                }
            }
        }
    }
    pz.full_ia[pz.n_dof] = static_cast<int64_t>(pz.full_ja.size());
    up_ia[pz.n_dof] = static_cast<int64_t>(up_ja.size());

    /* Pre-factorize SPD K_{phi,phi} ONCE via oneMKL PARDISO mtype = 2 (unless PCG forced) */
    pz.use_pardiso = false;
    if (pz.gauss_solver_policy != FULLMAG_FDM_PIEZO_GAUSS_SOLVER_PCG) {
        pz.gauss_pardiso = std::make_unique<MklPardisoElasticSolver>();
        std::string mkl_err;
        if (pz.gauss_pardiso->factorize_csr(
                static_cast<int64_t>(pz.n_dof), /*mtype=*/2, /*ooc_mode=*/0,
                up_ia, up_ja, up_vals, mkl_err)) {
            pz.use_pardiso = true;
        } else if (pz.gauss_solver_policy == FULLMAG_FDM_PIEZO_GAUSS_SOLVER_DIRECT) {
            err_out = "cpu_hpc_set_piezo: direct MKL PARDISO Gauss factorization failed: " + mkl_err;
            return false;
        } else {
            pz.gauss_pardiso.reset();
        }
    }

    /* Pre-allocate all hot-loop scratch & field buffers (zero allocations per step!) */
    pz.bc_voltages.assign(pz.bcs.size(), 0.0);
    pz.rhs_phi.assign(pz.n_dof, 0.0);
    pz.phi_dofs.assign(pz.n_dof, 0.0);
    pz.pcg_r.assign(pz.n_dof, 0.0);
    pz.pcg_z.assign(pz.n_dof, 0.0);
    pz.pcg_p.assign(pz.n_dof, 0.0);
    pz.pcg_ap.assign(pz.n_dof, 0.0);
    pz.cell_phi_e.assign(nc, 0.0);
    pz.cell_e_field.assign(3u * nc, 0.0);
    pz.cell_d_field.assign(3u * nc, 0.0);
    pz.cell_sigma_piezo.assign(6u * nc, 0.0);
    pz.cell_drv_piezo.assign(6u * nc, 0.0);
    pz.scratch_e_elec.assign(pz.n_pcell, 0.0);
    pz.scratch_e_coup.assign(pz.n_pcell, 0.0);
    pz.active = true;

    ws.piezo = std::move(pz);

    /* Tighten explicit CFL step for piezoelectric acoustic stiffening (C^D = C^E + e^T (eps^S)^-1 e) */
    if (ws.dt_mech_s > 0.0 && ws.mode != FULLMAG_FDM_MECH_MODE_IMPLICIT_HHT) {
        const bool z_implicit = ws.plane_stress_2d || (ws.mode == FULLMAG_FDM_MECH_MODE_IMEX_Z_HEVI);
        const double inv_h2 = ws.inv_dx * ws.inv_dx + ws.inv_dy * ws.inv_dy +
                              (z_implicit ? 0.0 : (ws.inv_dz * ws.inv_dz));
        const double inv_h = std::sqrt(std::max(inv_h2, 1.0e-30));
        const double safety = (ws.cfl_safety > 0.0 && ws.cfl_safety <= 1.0) ? ws.cfl_safety : 0.8;
        for (size_t mid = 1u; mid < ws.materials.size() && mid < ws.piezo.materials.size(); ++mid) {
            if (!ws.piezo.materials[mid].active) continue;
            const auto &em = ws.materials[mid];
            const auto &pm = ws.piezo.materials[mid];
            if (!(em.rho > 0.0)) continue;
            double e_frob2 = 0.0;
            for (int k = 0; k < 18; ++k) e_frob2 += pm.e_voigt[k] * pm.e_voigt[k];
            double eps6[6][6]{}, inv6[6][6]{};
            for (int r = 0; r < 3; ++r)
                for (int c = 0; c < 3; ++c) eps6[r][c] = pm.eps_s[r][c];
            double eps_min = std::min(pm.eps_s[0][0], std::min(pm.eps_s[1][1], pm.eps_s[2][2]));
            if (piezo_common::invert_small_spd_6(eps6, 3, inv6)) {
                double inv_frob = 0.0;
                for (int r = 0; r < 3; ++r)
                    for (int c = 0; c < 3; ++c) inv_frob += inv6[r][c] * inv6[r][c];
                if (inv_frob > 0.0) eps_min = std::min(eps_min, 1.0 / std::sqrt(inv_frob));
            }
            if (eps_min > 1.0e-30) {
                const double c_eff = em.rho * em.v_max * em.v_max + e_frob2 / eps_min;
                const double v_stiff = std::sqrt(c_eff / em.rho);
                if (v_stiff > 0.0) {
                    ws.dt_mech_s = std::min(ws.dt_mech_s, safety / (v_stiff * inv_h));
                }
            }
        }
    }

    /* Account for piezoelectric stiffening in IMEX-z vertical operator & force PARDISO re-init */
    ws.imex_z.initialized = false;
    if (ws.mkl_solver) {
        ws.mkl_solver->release();
    }
    return true;
}

bool cpu_hpc_get_piezo_scalars(
    const CpuHpcWorkspace &ws,
    fullmag_fdm_piezo_scalars_v1 &out_scalars)
{
    out_scalars.abi_version = FULLMAG_FDM_PIEZOELECTRIC_ABI_V1;
    out_scalars.struct_size = static_cast<uint32_t>(sizeof(fullmag_fdm_piezo_scalars_v1));
    out_scalars.piezo_active = ws.piezo.active ? 1u : 0u;
    out_scalars.reserved0 = 0u;
    if (!ws.piezo.active) {
        out_scalars.e_elec_j = 0.0;
        out_scalars.h_piezo_j = 0.0;
        out_scalars.gauss_residual_norm = 0.0;
        out_scalars.max_abs_phi_e_v = 0.0;
        return true;
    }
    out_scalars.e_elec_j = ws.piezo.last_e_elec_j;
    out_scalars.h_piezo_j = ws.piezo.last_h_piezo_j;
    out_scalars.gauss_residual_norm = ws.piezo.last_gauss_residual_norm;
    out_scalars.max_abs_phi_e_v = ws.piezo.last_max_abs_phi_e_v;
    return true;
}

bool cpu_hpc_piezo_solve_for_strain(
    CpuHpcWorkspace &ws,
    const double *cell_eps_voigt,
    double time_s,
    bool homogeneous,
    std::string &err_out)
{
    if (!ws.piezo.active) return true;
    auto &pz = ws.piezo;

    std::fill(pz.bc_voltages.begin(), pz.bc_voltages.end(), 0.0);
    if (!homogeneous) {
        const double *t_ptr = pz.env_times.empty() ? nullptr : pz.env_times.data();
        const double *v_ptr = pz.env_values.empty() ? nullptr : pz.env_values.data();
        for (size_t bi = 0; bi < pz.bcs.size(); ++bi) {
            pz.bc_voltages[bi] = piezo_common::eval_electric_bc_voltage(pz.bcs[bi], t_ptr, v_ptr, time_s);
        }
    }

    assemble_rhs_phi_cpu(ws, cell_eps_voigt, pz.bc_voltages, homogeneous, pz.rhs_phi);

    double gauss_res = 0.0;
    if (!solve_kpp_cpu(pz, pz.rhs_phi.data(), pz.phi_dofs.data(), gauss_res, err_out)) {
        return false;
    }

    if (!homogeneous) {
        std::fill(pz.cell_phi_e.begin(), pz.cell_phi_e.end(), 0.0);
        std::fill(pz.cell_e_field.begin(), pz.cell_e_field.end(), 0.0);
        std::fill(pz.cell_d_field.begin(), pz.cell_d_field.end(), 0.0);
    }
    std::fill(pz.cell_sigma_piezo.begin(), pz.cell_sigma_piezo.end(), 0.0);

    const double vc = ws.vc;
    const uint32_t n_pcell = pz.n_pcell;
#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
    #pragma omp parallel for schedule(static)
#endif
    for (uint32_t pd = 0; pd < n_pcell; ++pd) {
        const auto &cd = pz.cells[pd];
        const uint64_t c = cd.cell_idx;
        const auto &pmat = pz.materials[cd.mat_id];
        const double zero_eps[6] = {0.0, 0.0, 0.0, 0.0, 0.0, 0.0};
        const double *eps = (cell_eps_voigt != nullptr) ? &cell_eps_voigt[6u * c] : zero_eps;

        double g_k[6] = {0.0, 0.0, 0.0, 0.0, 0.0, 0.0};
        for (uint8_t a = 0; a < cd.k_count; ++a) {
            const uint8_t s = cd.k_slots[a];
            double gs = 0.0;
            if (cd.slot_d0[s] >= 0) gs += cd.slot_w0[s] * pz.phi_dofs[static_cast<size_t>(cd.slot_d0[s])];
            if (cd.slot_d1[s] >= 0) gs += cd.slot_w1[s] * pz.phi_dofs[static_cast<size_t>(cd.slot_d1[s])];
            if (!homogeneous && cd.slot_kind[s] == piezo_common::kSlotDirichlet &&
                cd.slot_bc_idx[s] >= 0 && cd.slot_bc_weight[s] != 0.0) {
                gs += cd.slot_dir_scale[s] * cd.slot_bc_weight[s] *
                      pz.bc_voltages[static_cast<size_t>(cd.slot_bc_idx[s])];
            }
            g_k[a] = gs;
        }

        double e_vec[3]{}, d_vec[3]{}, sig_p[6]{};
        double e_elec_c = 0.0, e_coup_c = 0.0;
        piezo_common::reconstruct_cell_piezo_fields(
            pmat.e_voigt, pmat.eps_s, eps,
            cd.k_count, cd.k_slots, cd.oc_count, cd.oc_slots,
            cd.e6, cd.oc_from_k, cd.oc_from_eps,
            g_k, vc, e_vec, d_vec, sig_p, e_elec_c, e_coup_c);

        for (int i = 0; i < 6; ++i) pz.cell_sigma_piezo[6u * c + i] = sig_p[i];
        if (!homogeneous) {
            pz.cell_phi_e[c] = pz.phi_dofs[cd.phi_dof];
            pz.cell_e_field[3u * c + 0u] = e_vec[0];
            pz.cell_e_field[3u * c + 1u] = e_vec[1];
            pz.cell_e_field[3u * c + 2u] = e_vec[2];
            pz.cell_d_field[3u * c + 0u] = d_vec[0];
            pz.cell_d_field[3u * c + 1u] = d_vec[1];
            pz.cell_d_field[3u * c + 2u] = d_vec[2];
            pz.scratch_e_elec[pd] = e_elec_c;
            pz.scratch_e_coup[pd] = e_coup_c;
        }
    }

    if (!homogeneous) {
        pz.last_e_elec_j = deterministic_tree_sum_f64(pz.scratch_e_elec.data(), n_pcell);
        pz.last_e_coup_j = deterministic_tree_sum_f64(pz.scratch_e_coup.data(), n_pcell);
        pz.last_gauss_residual_norm = gauss_res;
        pz.last_max_abs_phi_e_v = deterministic_tree_max_abs_f64(pz.phi_dofs.data(), pz.n_dof);
    }
    return true;
}

void cpu_hpc_piezo_eval_given_phi(
    CpuHpcWorkspace &ws,
    const double *cell_eps_voigt,
    const double *phi_dofs_in,
    double time_s,
    bool homogeneous,
    double *out_sigma_piezo,
    double *out_gauss_residual_vec)
{
    if (!ws.piezo.active) return;
    auto &pz = ws.piezo;

    std::fill(pz.bc_voltages.begin(), pz.bc_voltages.end(), 0.0);
    if (!homogeneous) {
        const double *t_ptr = pz.env_times.empty() ? nullptr : pz.env_times.data();
        const double *v_ptr = pz.env_values.empty() ? nullptr : pz.env_values.data();
        for (size_t bi = 0; bi < pz.bcs.size(); ++bi) {
            pz.bc_voltages[bi] = piezo_common::eval_electric_bc_voltage(pz.bcs[bi], t_ptr, v_ptr, time_s);
        }
    }

    if (out_sigma_piezo != nullptr) {
        std::fill(out_sigma_piezo, out_sigma_piezo + 6u * ws.n_cells, 0.0);
        const double vc = ws.vc;
        const uint32_t n_pcell = pz.n_pcell;
#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
        #pragma omp parallel for schedule(static)
#endif
        for (uint32_t pd = 0; pd < n_pcell; ++pd) {
            const auto &cd = pz.cells[pd];
            const uint64_t c = cd.cell_idx;
            const auto &pmat = pz.materials[cd.mat_id];
            const double zero_eps[6] = {0.0, 0.0, 0.0, 0.0, 0.0, 0.0};
            const double *eps = (cell_eps_voigt != nullptr) ? &cell_eps_voigt[6u * c] : zero_eps;

            double g_k[6] = {0.0, 0.0, 0.0, 0.0, 0.0, 0.0};
            for (uint8_t a = 0; a < cd.k_count; ++a) {
                const uint8_t s = cd.k_slots[a];
                double gs = 0.0;
                if (phi_dofs_in != nullptr) {
                    if (cd.slot_d0[s] >= 0) gs += cd.slot_w0[s] * phi_dofs_in[static_cast<size_t>(cd.slot_d0[s])];
                    if (cd.slot_d1[s] >= 0) gs += cd.slot_w1[s] * phi_dofs_in[static_cast<size_t>(cd.slot_d1[s])];
                }
                if (!homogeneous && cd.slot_kind[s] == piezo_common::kSlotDirichlet &&
                    cd.slot_bc_idx[s] >= 0 && cd.slot_bc_weight[s] != 0.0) {
                    gs += cd.slot_dir_scale[s] * cd.slot_bc_weight[s] *
                          pz.bc_voltages[static_cast<size_t>(cd.slot_bc_idx[s])];
                }
                g_k[a] = gs;
            }

            double e_vec[3]{}, d_vec[3]{}, sig_p[6]{};
            double e_elec_c = 0.0, e_coup_c = 0.0;
            piezo_common::reconstruct_cell_piezo_fields(
                pmat.e_voigt, pmat.eps_s, eps,
                cd.k_count, cd.k_slots, cd.oc_count, cd.oc_slots,
                cd.e6, cd.oc_from_k, cd.oc_from_eps,
                g_k, vc, e_vec, d_vec, sig_p, e_elec_c, e_coup_c);
            for (int i = 0; i < 6; ++i) out_sigma_piezo[6u * c + i] = sig_p[i];
        }
    }

    if (out_gauss_residual_vec != nullptr) {
        assemble_rhs_phi_cpu(ws, cell_eps_voigt, pz.bc_voltages, homogeneous, pz.rhs_phi);
        if (phi_dofs_in != nullptr) {
            spmv_kpp_cpu(pz, phi_dofs_in, pz.pcg_ap.data());
            for (uint32_t d = 0; d < pz.n_dof; ++d) {
                out_gauss_residual_vec[d] = pz.rhs_phi[d] - pz.pcg_ap[d];
            }
        } else {
            for (uint32_t d = 0; d < pz.n_dof; ++d) {
                out_gauss_residual_vec[d] = pz.rhs_phi[d];
            }
        }
    }
}

bool cpu_hpc_piezo_has_nonzero_shear(const CpuHpcWorkspace &ws) {
    if (!ws.piezo.active) return false;
    for (const auto &cd : ws.piezo.cells) {
        const uint64_t base = 6u * cd.cell_idx;
        if (ws.piezo.cell_sigma_piezo[base + 3u] != 0.0 ||
            ws.piezo.cell_sigma_piezo[base + 4u] != 0.0 ||
            ws.piezo.cell_sigma_piezo[base + 5u] != 0.0) {
            return true;
        }
    }
    return false;
}

void cpu_hpc_piezo_merge_drive_stress(CpuHpcWorkspace &ws) {
    if (!ws.piezo.active) return;
    const uint64_t n6 = 6u * ws.n_cells;
    const bool has_drv = !ws.drives.cell_entries.empty();
    const double *drv = has_drv ? ws.cell_drive_stress.data() : nullptr;
    const double *sp = ws.piezo.cell_sigma_piezo.data();
    double *dst = ws.piezo.cell_drv_piezo.data();
#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
    #pragma omp parallel for schedule(static)
#endif
    for (uint64_t i = 0; i < n6; ++i) {
        dst[i] = (drv != nullptr ? drv[i] : 0.0) + sp[i];
    }
}

} // namespace cpu
} // namespace fdm
} // namespace fullmag
