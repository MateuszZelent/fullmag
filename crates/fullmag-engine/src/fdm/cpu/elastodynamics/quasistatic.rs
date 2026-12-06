//! Multi-component Quasistatic Elasticity Solver (`K_FDM u = f_mel(m) + f_ext`)
//! with exact per-component RBM nullspace projection (`6 * N_free_comp`,
//! `RollerSymmetry = 3`, easy-axis rotation `= 4`, `PlaneStress2D = 3`),
//! 3-2-1 isostatic pin discovery, strict Fredholm compatibility check, and
//! symmetric nullspace-projected PCG (`03` §3.3.C, `0710` §3.4).

use fullmag_ir::FdmMechanicalLayoutIR;

use crate::EngineError;

use super::absorbers_and_drives::{
    AcousticDriveEvaluator, AdeCfsPmlEngine, AdeCfsPmlState, ThermalMechanicalBath,
};
use super::boundary_closure::Bdf2SurfaceHistory;
use super::implicit_hht::{
    add_cell_pressure_force, apply_linear_stiffness_viscous_action_mode,
    apply_linear_stiffness_viscous_action_src,
};
use super::staggered_grid::{
    CellMagneticAnisotropy, ElasticStiffnessMode, MechanicalMagneticSource, StaggeredVirieuxGrid,
};
use super::verlet_multirate::{
    evaluate_total_forces_ex, evaluate_total_forces_v21, ForceEvalScratch,
};

/// Orthonormal rigid-body nullspace mode stored across `(ux, uy, uz)` face arrays.
#[derive(Debug, Clone)]
pub struct RbmMode {
    pub component_id: usize,
    pub ux: Vec<f64>,
    pub uy: Vec<f64>,
    pub uz: Vec<f64>,
}

/// Summary of one quasistatic elasticity solve.
#[derive(Debug, Clone)]
pub struct QuasistaticSolveReport {
    pub iterations: usize,
    pub rel_residual: f64,
    pub abs_residual: f64,
    pub rhs_norm: f64,
    pub rbm_nullspace_dim: usize,
    pub pin_dofs: Vec<(u8, usize)>,
}

#[inline]
fn dot3(ax: &[f64], ay: &[f64], az: &[f64], bx: &[f64], by: &[f64], bz: &[f64]) -> f64 {
    let sx: f64 = ax.iter().zip(bx).map(|(a, b)| a * b).sum();
    let sy: f64 = ay.iter().zip(by).map(|(a, b)| a * b).sum();
    let sz: f64 = az.iter().zip(bz).map(|(a, b)| a * b).sum();
    sx + sy + sz
}

#[inline]
fn norm3(ax: &[f64], ay: &[f64], az: &[f64]) -> f64 {
    dot3(ax, ay, az, ax, ay, az).sqrt()
}

fn free_face_component(grid: &StaggeredVirieuxGrid, info: &super::staggered_grid::FaceDofInfo) -> usize {
    if !info.active || info.is_dirichlet {
        return usize::MAX;
    }
    if info.c_minus != usize::MAX && grid.cell_component[info.c_minus] != usize::MAX {
        grid.cell_component[info.c_minus]
    } else if info.c_plus != usize::MAX {
        grid.cell_component[info.c_plus]
    } else {
        usize::MAX
    }

}

/// Exact Jacobi eigensolver for a small `n x n` (`n <= 6`) symmetric matrix.
/// Returns `(eigenvalues, eigenvectors_as_columns)` where `vecs[row][col]`.
fn symmetric_eigen_small(mut a: [[f64; 6]; 6], n: usize) -> ([f64; 6], [[f64; 6]; 6]) {
    let mut v = [[0.0_f64; 6]; 6];
    for i in 0..n {
        v[i][i] = 1.0;
    }
    for _ in 0..64 {
        let mut max_off = 0.0_f64;
        for p in 0..n {
            for q in (p + 1)..n {
                let apq = a[p][q];
                max_off = max_off.max(apq.abs());
                if apq.abs() <= 1.0e-18 {
                    continue;
                }
                let tau = (a[q][q] - a[p][p]) / (2.0 * apq);
                let t = if tau >= 0.0 {
                    1.0 / (tau + (1.0 + tau * tau).sqrt())
                } else {
                    -1.0 / (-tau + (1.0 + tau * tau).sqrt())
                };
                let c = 1.0 / (1.0 + t * t).sqrt();
                let s = t * c;
                let app = a[p][p] - t * apq;
                let aqq = a[q][q] + t * apq;
                a[p][p] = app;
                a[q][q] = aqq;
                a[p][q] = 0.0;
                a[q][p] = 0.0;
                for r in 0..n {
                    if r != p && r != q {
                        let arp = a[r][p];
                        let arq = a[r][q];
                        a[r][p] = c * arp - s * arq;
                        a[p][r] = a[r][p];
                        a[r][q] = s * arp + c * arq;
                        a[q][r] = a[r][q];
                    }
                }
                for r in 0..n {
                    let vrp = v[r][p];
                    let vrq = v[r][q];
                    v[r][p] = c * vrp - s * vrq;
                    v[r][q] = s * vrp + c * vrq;
                }
            }
        }
        if max_off <= 1.0e-16 {
            break;
        }
    }
    let mut eigs = [0.0_f64; 6];
    for i in 0..n {
        eigs[i] = a[i][i];
    }
    (eigs, v)
}

/// On a boundary-compatible rigid basis, the elastic response vanishes analytically.
/// Subtract its computed action before projecting the condensed magnetic stiffness.
fn classify_rigid_curvature(
    grid: &StaggeredVirieuxGrid,
    basis: &[RbmMode],
    mag_src: MechanicalMagneticSource<'_>,
    scratch: &mut ForceEvalScratch,
    ghost: &mut Vec<f64>,
    kx: &mut [f64],
    ky: &mut [f64],
    kz: &mut [f64],
) -> Result<Vec<RbmMode>, EngineError> {
    let n = basis.len();
    let mut gram = [[0.0; 6]; 6];
    let (mut bx, mut by, mut bz) = (vec![0.0; kx.len()], vec![0.0; ky.len()], vec![0.0; kz.len()]);
    let mut scale = 0.0_f64;
    let is_ps2d = grid.layout == FdmMechanicalLayoutIR::PlaneStress2D;
    let geom_mode = if grid.use_mixed_up_incompressible && !is_ps2d {
        ElasticStiffnessMode::AugmentedLagrangian
    } else {
        ElasticStiffnessMode::Full
    };
    for (col, q) in basis.iter().enumerate() {
        apply_linear_stiffness_viscous_action_mode(
            grid,
            &q.ux,
            &q.uy,
            &q.uz,
            1.0,
            0.0,
            MechanicalMagneticSource::None,
            geom_mode,
            scratch,
            ghost,
            &mut bx,
            &mut by,
            &mut bz,
        )?;
        apply_linear_stiffness_viscous_action_mode(
            grid,
            &q.ux,
            &q.uy,
            &q.uz,
            1.0,
            0.0,
            mag_src,
            geom_mode,
            scratch,
            ghost,
            kx,
            ky,
            kz,
        )?;
        for (v, base) in kx.iter_mut().zip(&bx).chain(ky.iter_mut().zip(&by)).chain(kz.iter_mut().zip(&bz)) {
            *v -= base;
        }
        let column_scale = norm3(&bx, &by, &bz).hypot(norm3(kx, ky, kz));
        if !column_scale.is_finite() {
            return Err(EngineError::new("non-finite rigid curvature action"));
        }
        scale = scale.max(column_scale);
        for (row, t) in basis.iter().enumerate() {
            gram[row][col] = dot3(&t.ux, &t.uy, &t.uz, kx, ky, kz);
        }
    }
    if scale == 0.0 { return Ok(basis.to_vec()); }
    for i in 0..n {
        for j in i..n {
            let value = 0.5 * (gram[i][j] / scale + gram[j][i] / scale);
            gram[i][j] = value;
            gram[j][i] = value;
        }
    }
    let (eigs, axes) = symmetric_eigen_small(gram, n);
    let tol = 128.0 * n as f64 * f64::EPSILON;
    let mut null = Vec::new();
    for (k, &ev) in eigs[..n].iter().enumerate() {
        if !ev.is_finite() || ev < -tol {
            return Err(EngineError::new(format!(
                "quasistatic rotational instability on component {}: rigid curvature {:.3e} N/m",
                basis[0].component_id, ev * scale)));
        }
        if ev.abs() <= tol {
            let mut mode = RbmMode { component_id: basis[0].component_id,
                ux: vec![0.0; kx.len()], uy: vec![0.0; ky.len()], uz: vec![0.0; kz.len()] };
            for (j, q) in basis.iter().enumerate() {
                let w = axes[j][k];
                for (v, x) in mode.ux.iter_mut().zip(&q.ux).chain(mode.uy.iter_mut().zip(&q.uy))
                    .chain(mode.uz.iter_mut().zip(&q.uz)) {
                    *v += w * x;
                }
            }
            null.push(mode);
        }
    }
    Ok(null)
}

/// Discover the exact orthonormal per-component RBM nullspace basis `Q_rbm` of
/// `K_stat = K_FDM + K_rot(m)` and validate positive semi-definiteness (detecting
/// hard-axis Melcher rotational instability in strict mode, `03:796`).
pub fn build_rbm_nullspace(
    grid: &StaggeredVirieuxGrid,
    m_now: Option<&[[f64; 3]]>,
    ani_mech: Option<&[CellMagneticAnisotropy]>,
    scratch: &mut ForceEvalScratch,
) -> Result<(Vec<RbmMode>, Vec<(u8, usize)>), EngineError> {
    build_rbm_nullspace_src(
        grid,
        MechanicalMagneticSource::from_option(m_now, ani_mech),
        scratch,
    )
}

/// Unified RBM nullspace discovery accepting SingleGrid or Multilayer magnetic sources.
pub fn build_rbm_nullspace_src(
    grid: &StaggeredVirieuxGrid,
    mag_src: MechanicalMagneticSource<'_>,
    scratch: &mut ForceEvalScratch,
) -> Result<(Vec<RbmMode>, Vec<(u8, usize)>), EngineError> {
    let nfx = grid.n_fx;
    let nfy = grid.n_fy;
    let nfz = grid.n_fz;
    let is_ps2d = grid.layout == FdmMechanicalLayoutIR::PlaneStress2D;

    // Identify only geometric constraints with the elastic, spin-independent stiffness.
    let geom_mode = if grid.use_mixed_up_incompressible && !is_ps2d {
        ElasticStiffnessMode::AugmentedLagrangian
    } else {
        ElasticStiffnessMode::Full
    };
    let c_max = grid
        .materials
        .iter()
        .map(|m| {
            let cm = m.normal_stiffness_matrix(geom_mode);
            cm[0][0].max(cm[1][1]).max(cm[2][2])
        })
        .fold(1.0_f64, f64::max);
    let h_min = grid.cell_m[0].min(grid.cell_m[1]).min(grid.cell_m[2]).max(1.0e-30);
    let k_scale = c_max * grid.vc / (h_min * h_min);
    let geometric_tol = 1.0e-9;

    // Map each face to its connected component (usize::MAX if air or Dirichlet).
    let face_comp = |info: &super::staggered_grid::FaceDofInfo| free_face_component(grid, info);
    let fx_comp: Vec<usize> = grid.faces_x.iter().map(face_comp).collect();
    let fy_comp: Vec<usize> = grid.faces_y.iter().map(face_comp).collect();
    let fz_comp: Vec<usize> = grid.faces_z.iter().map(face_comp).collect();

    let mut modes = Vec::new();
    let mut ghost_tmp = vec![0.0_f64; grid.ghost_edges.len()];
    let mut kx = vec![0.0_f64; nfx];
    let mut ky = vec![0.0_f64; nfy];
    let mut kz = vec![0.0_f64; nfz];

    for comp in 0..grid.n_components {
        // Compute centroid and span of component `comp`.
        let mut center = [0.0_f64; 3];
        let mut count = 0usize;
        let mut bmin = [f64::INFINITY; 3];
        let mut bmax = [f64::NEG_INFINITY; 3];
        for c in 0..grid.cell_count() {
            if grid.cell_component[c] == comp {
                let p = grid.cell_position(c);
                for a in 0..3 {
                    center[a] += p[a];
                    bmin[a] = bmin[a].min(p[a]);
                    bmax[a] = bmax[a].max(p[a]);
                }
                count += 1;
            }
        }
        if count == 0 {
            continue;
        }
        for a in 0..3 {
            center[a] /= count as f64;
        }
        let span = (bmax[0] - bmin[0])
            .max(bmax[1] - bmin[1])
            .max(bmax[2] - bmin[2])
            .max(h_min);

        // Build candidate rigid-body motion vectors on component `comp`.
        // 3D: [Tx, Ty, Tz, Rx, Ry, Rz]; PlaneStress2D: [Tx, Ty, Rz].
        let cand_kinds: &[u8] = if is_ps2d {
            &[0, 1, 5]
        } else {
            &[0, 1, 2, 3, 4, 5]
        };

        let mut basis: Vec<(Vec<f64>, Vec<f64>, Vec<f64>)> = Vec::with_capacity(6);
        for &kind in cand_kinds {
            let mut rx = vec![0.0_f64; nfx];
            let mut ry = vec![0.0_f64; nfy];
            let mut rz = vec![0.0_f64; nfz];
            match kind {
                0 => {
                    for i in 0..nfx {
                        if fx_comp[i] == comp {
                            rx[i] = 1.0;
                        }
                    }
                }
                1 => {
                    for i in 0..nfy {
                        if fy_comp[i] == comp {
                            ry[i] = 1.0;
                        }
                    }
                }
                2 => {
                    for i in 0..nfz {
                        if fz_comp[i] == comp {
                            rz[i] = 1.0;
                        }
                    }
                }
                3 => {
                    // Rx: u_y = -(z - z0)/L, u_z = +(y - y0)/L
                    for i in 0..nfy {
                        if fy_comp[i] == comp {
                            let p = grid.face_position(1, i);
                            ry[i] = -(p[2] - center[2]) / span;
                        }
                    }
                    for i in 0..nfz {
                        if fz_comp[i] == comp {
                            let p = grid.face_position(2, i);
                            rz[i] = (p[1] - center[1]) / span;
                        }
                    }
                }
                4 => {
                    // Ry: u_x = +(z - z0)/L, u_z = -(x - x0)/L
                    for i in 0..nfx {
                        if fx_comp[i] == comp {
                            let p = grid.face_position(0, i);
                            rx[i] = (p[2] - center[2]) / span;
                        }
                    }
                    for i in 0..nfz {
                        if fz_comp[i] == comp {
                            let p = grid.face_position(2, i);
                            rz[i] = -(p[0] - center[0]) / span;
                        }
                    }
                }
                5 => {
                    // Rz: u_x = -(y - y0)/L, u_y = +(x - x0)/L
                    for i in 0..nfx {
                        if fx_comp[i] == comp {
                            let p = grid.face_position(0, i);
                            rx[i] = -(p[1] - center[1]) / span;
                        }
                    }
                    for i in 0..nfy {
                        if fy_comp[i] == comp {
                            let p = grid.face_position(1, i);
                            ry[i] = (p[0] - center[0]) / span;
                        }
                    }
                }
                _ => {}
            }
            // Modified Gram–Schmidt orthonormalization against existing basis vectors.
            for (bx, by, bz) in &basis {
                let d = dot3(&rx, &ry, &rz, bx, by, bz);
                for i in 0..nfx {
                    rx[i] -= d * bx[i];
                }
                for i in 0..nfy {
                    ry[i] -= d * by[i];
                }
                for i in 0..nfz {
                    rz[i] -= d * bz[i];
                }
            }
            let nrm = norm3(&rx, &ry, &rz);
            if nrm > 1.0e-12 {
                let inv = 1.0 / nrm;
                for v in &mut rx {
                    *v *= inv;
                }
                for v in &mut ry {
                    *v *= inv;
                }
                for v in &mut rz {
                    *v *= inv;
                }
                basis.push((rx, ry, rz));
            }
        }

        let m_dim = basis.len();
        if m_dim == 0 {
            continue;
        }

        // Some trial rotations intersect constraints or wrap across a periodic seam.
        // Discover the geometrically admissible subspace before applying lattice rotation.
        let first = modes.len();
        let mut g_mat = [[0.0_f64; 6]; 6];
        for b in 0..m_dim {
            apply_linear_stiffness_viscous_action_mode(
                grid,
                &basis[b].0,
                &basis[b].1,
                &basis[b].2,
                1.0,
                0.0,
                MechanicalMagneticSource::None,
                geom_mode,
                scratch,
                &mut ghost_tmp,
                &mut kx,
                &mut ky,
                &mut kz,
            )?;
            for a in 0..=b {
                let val = dot3(&basis[a].0, &basis[a].1, &basis[a].2, &kx, &ky, &kz);
                g_mat[a][b] = val / k_scale;
                g_mat[b][a] = val / k_scale;
            }
        }

        let (eigs, evecs) = symmetric_eigen_small(g_mat, m_dim);
        for k in 0..m_dim {
            if !eigs[k].is_finite() || eigs[k] < -geometric_tol {
                return Err(EngineError::new(format!("invalid elastic rigid-mode stiffness on component {comp}")));
            }
            if eigs[k].abs() <= geometric_tol {
                // Combine basis vectors using eigenvector column `k`.
                let mut mx = vec![0.0_f64; nfx];
                let mut my = vec![0.0_f64; nfy];
                let mut mz = vec![0.0_f64; nfz];
                for a in 0..m_dim {
                    let w = evecs[a][k];
                    if w == 0.0 {
                        continue;
                    }
                    for i in 0..nfx {
                        mx[i] += w * basis[a].0[i];
                    }
                    for i in 0..nfy {
                        my[i] += w * basis[a].1[i];
                    }
                    for i in 0..nfz {
                        mz[i] += w * basis[a].2[i];
                    }
                }
                let nrm = norm3(&mx, &my, &mz);
                if nrm > 1.0e-14 {
                    let inv = 1.0 / nrm;
                    for v in &mut mx {
                        *v *= inv;
                    }
                    for v in &mut my {
                        *v *= inv;
                    }
                    for v in &mut mz {
                        *v *= inv;
                    }
                    modes.push(RbmMode {
                        component_id: comp,
                        ux: mx,
                        uy: my,
                        uz: mz,
                    });
                }
            }
        }
        if (grid.include_lattice_rotation || grid.has_any_shape_rotation)
            && mag_src.is_some()
            && modes.len() > first
        {
            let geometric = modes.split_off(first);
            modes.extend(classify_rigid_curvature(grid, &geometric, mag_src, scratch,
                &mut ghost_tmp, &mut kx, &mut ky, &mut kz)?);
        }
    }

    // Identify 3-2-1 isostatic pin DOFs via greedy max-pivot selection on `modes` (exact rank = modes.len()).
    let mut pin_dofs = Vec::with_capacity(modes.len());
    let mut remaining: Vec<Vec<f64>> = modes
        .iter()
        .map(|m| {
            let mut v = Vec::with_capacity(nfx + nfy + nfz);
            v.extend_from_slice(&m.ux);
            v.extend_from_slice(&m.uy);
            v.extend_from_slice(&m.uz);
            v
        })
        .collect();
    for k in 0..remaining.len() {
        let mut best_idx = 0usize;
        let mut best_abs = 0.0_f64;
        for (i, &val) in remaining[k].iter().enumerate() {
            if val.abs() > best_abs {
                best_abs = val.abs();
                best_idx = i;
            }
        }
        if best_abs > 1.0e-14 {
            let (axis, local) = if best_idx < nfx {
                (0u8, best_idx)
            } else if best_idx < nfx + nfy {
                (1u8, best_idx - nfx)
            } else {
                (2u8, best_idx - nfx - nfy)
            };
            pin_dofs.push((axis, local));
            let piv = remaining[k][best_idx];
            for j in (k + 1)..remaining.len() {
                let fac = remaining[j][best_idx] / piv;
                if fac != 0.0 {
                    for i in 0..remaining[j].len() {
                        remaining[j][i] -= fac * remaining[k][i];
                    }
                }
            }
        }
    }

    Ok((modes, pin_dofs))
}

/// Project vector `(vx, vy, vz)` onto the orthogonal complement of `rbm_modes`:
/// `v <- v - sum_k (q_k^T v) q_k`.
#[inline]
pub fn project_out_rbm(rbm_modes: &[RbmMode], vx: &mut [f64], vy: &mut [f64], vz: &mut [f64]) {
    for mode in rbm_modes {
        let d = dot3(&mode.ux, &mode.uy, &mode.uz, vx, vy, vz);
        if d == 0.0 {
            continue;
        }
        for i in 0..vx.len() {
            vx[i] -= d * mode.ux[i];
        }
        for i in 0..vy.len() {
            vy[i] -= d * mode.uy[i];
        }
        for i in 0..vz.len() {
            vz[i] -= d * mode.uz[i];
        }
    }
}

/// Solve the static equilibrium `K_FDM u = f_mel(m) + f_ext(t)` on `StaggeredVirieuxGrid`
/// to relative Euclidean residual `<= rtol` using exact per-component RBM nullspace
/// projection, Fredholm compatibility check, and symmetric nullspace-projected PCG.
#[allow(clippy::too_many_arguments)]
pub fn solve_quasistatic_equilibrium(
    grid: &StaggeredVirieuxGrid,
    ux: &mut [f64],
    uy: &mut [f64],
    uz: &mut [f64],
    vx: &mut [f64],
    vy: &mut [f64],
    vz: &mut [f64],
    ghost_eps: &mut Vec<f64>,
    bdf2_hist: &mut Bdf2SurfaceHistory,
    pml_state: &mut AdeCfsPmlState,
    scratch: &mut ForceEvalScratch,
    m_now: Option<&[[f64; 3]]>,
    ani_mech: Option<&[CellMagneticAnisotropy]>,
    drives: &AcousticDriveEvaluator,
    pml: &AdeCfsPmlEngine,
    thermal: &ThermalMechanicalBath,
    t_s: f64,
    rtol: f64,
    max_iters: usize,
) -> Result<QuasistaticSolveReport, EngineError> {
    solve_quasistatic_equilibrium_src(
        grid,
        ux,
        uy,
        uz,
        vx,
        vy,
        vz,
        ghost_eps,
        bdf2_hist,
        pml_state,
        scratch,
        MechanicalMagneticSource::from_option(m_now, ani_mech),
        drives,
        pml,
        thermal,
        t_s,
        rtol,
        max_iters,
    )
}

/// Unified quasistatic equilibrium solver supporting SingleGrid and Multilayer magnetic sources.
#[allow(clippy::too_many_arguments)]
pub fn solve_quasistatic_equilibrium_src(
    grid: &StaggeredVirieuxGrid,
    ux: &mut [f64],
    uy: &mut [f64],
    uz: &mut [f64],
    vx: &mut [f64],
    vy: &mut [f64],
    vz: &mut [f64],
    ghost_eps: &mut Vec<f64>,
    bdf2_hist: &mut Bdf2SurfaceHistory,
    pml_state: &mut AdeCfsPmlState,
    scratch: &mut ForceEvalScratch,
    mag_src: MechanicalMagneticSource<'_>,
    drives: &AcousticDriveEvaluator,
    pml: &AdeCfsPmlEngine,
    thermal: &ThermalMechanicalBath,
    t_s: f64,
    rtol: f64,
    max_iters: usize,
) -> Result<QuasistaticSolveReport, EngineError> {
    let mut dummy_p = Vec::new();
    let mut dummy_p_valid = false;
    solve_quasistatic_equilibrium_with_pressure_src(
        grid,
        ux,
        uy,
        uz,
        vx,
        vy,
        vz,
        &mut dummy_p,
        &mut dummy_p_valid,
        ghost_eps,
        bdf2_hist,
        pml_state,
        scratch,
        mag_src,
        drives,
        pml,
        thermal,
        t_s,
        rtol,
        max_iters,
    )
}

/// v2.1 quasistatic equilibrium solver supporting exact finite-`lambda_split` Augmented-Lagrangian
/// Uzawa mixed `u-p` saddle-point solves when `grid.use_mixed_up_incompressible && !PlaneStress2D`.
/// Dispatches bit-for-bit to primal nullspace-projected PCG when mixed `u-p` is inactive.
#[allow(clippy::too_many_arguments)]
pub fn solve_quasistatic_equilibrium_with_pressure_src(
    grid: &StaggeredVirieuxGrid,
    ux: &mut [f64],
    uy: &mut [f64],
    uz: &mut [f64],
    vx: &mut [f64],
    vy: &mut [f64],
    vz: &mut [f64],
    cell_pressure: &mut Vec<f64>,
    cell_pressure_valid: &mut bool,
    ghost_eps: &mut Vec<f64>,
    bdf2_hist: &mut Bdf2SurfaceHistory,
    pml_state: &mut AdeCfsPmlState,
    scratch: &mut ForceEvalScratch,
    mag_src: MechanicalMagneticSource<'_>,
    drives: &AcousticDriveEvaluator,
    pml: &AdeCfsPmlEngine,
    thermal: &ThermalMechanicalBath,
    t_s: f64,
    rtol: f64,
    max_iters: usize,
) -> Result<QuasistaticSolveReport, EngineError> {
    let is_ps2d = grid.layout == FdmMechanicalLayoutIR::PlaneStress2D;
    if grid.use_mixed_up_incompressible && !is_ps2d {
        return solve_quasistatic_equilibrium_mixed_up_src(
            grid,
            ux,
            uy,
            uz,
            vx,
            vy,
            vz,
            cell_pressure,
            cell_pressure_valid,
            ghost_eps,
            bdf2_hist,
            pml_state,
            scratch,
            mag_src,
            drives,
            pml,
            thermal,
            t_s,
            rtol,
            max_iters,
        );
    }
    *cell_pressure_valid = false;
    solve_quasistatic_equilibrium_primal_src(
        grid,
        ux,
        uy,
        uz,
        vx,
        vy,
        vz,
        ghost_eps,
        bdf2_hist,
        pml_state,
        scratch,
        mag_src,
        drives,
        pml,
        thermal,
        t_s,
        rtol,
        max_iters,
    )
}

#[allow(clippy::too_many_arguments)]
fn solve_quasistatic_equilibrium_mixed_up_src(
    grid: &StaggeredVirieuxGrid,
    ux: &mut [f64],
    uy: &mut [f64],
    uz: &mut [f64],
    vx: &mut [f64],
    vy: &mut [f64],
    vz: &mut [f64],
    cell_pressure: &mut Vec<f64>,
    cell_pressure_valid: &mut bool,
    ghost_eps: &mut Vec<f64>,
    bdf2_hist: &mut Bdf2SurfaceHistory,
    pml_state: &mut AdeCfsPmlState,
    scratch: &mut ForceEvalScratch,
    mag_src: MechanicalMagneticSource<'_>,
    drives: &AcousticDriveEvaluator,
    pml: &AdeCfsPmlEngine,
    _thermal: &ThermalMechanicalBath,
    t_s: f64,
    rtol: f64,
    max_iters: usize,
) -> Result<QuasistaticSolveReport, EngineError> {
    let nc = grid.cell_count();
    let nfx = grid.n_fx;
    let nfy = grid.n_fy;
    let nfz = grid.n_fz;
    let zero_vx = vec![0.0_f64; nfx];
    let zero_vy = vec![0.0_f64; nfy];
    let zero_vz = vec![0.0_f64; nfz];

    vx.fill(0.0);
    vy.fill(0.0);
    vz.fill(0.0);

    // 1. Exact per-component RBM nullspace & rotational curvature stability check.
    let (rbm_modes, pin_dofs) = build_rbm_nullspace_src(grid, mag_src, scratch)?;

    // 2. Lift inhomogeneous Dirichlet values.
    let mut u_lift_x = vec![0.0_f64; nfx];
    let mut u_lift_y = vec![0.0_f64; nfy];
    let mut u_lift_z = vec![0.0_f64; nfz];
    for (i, info) in grid.faces_x.iter().enumerate() {
        if info.active && info.is_dirichlet {
            u_lift_x[i] = info.dirichlet_value;
        }
    }
    for (i, info) in grid.faces_y.iter().enumerate() {
        if info.active && info.is_dirichlet {
            u_lift_y[i] = info.dirichlet_value;
        }
    }
    for (i, info) in grid.faces_z.iter().enumerate() {
        if info.active && info.is_dirichlet {
            u_lift_z[i] = info.dirichlet_value;
        }
    }

    let no_pml = AdeCfsPmlEngine {
        enabled: false,
        axes: pml.axes.clone(),
    };
    let no_thermal = ThermalMechanicalBath {
        enabled: false,
        temperature_k: 0.0,
        seed: 0,
        mat_eta_cholesky: Vec::new(),
        has_kv_noise: false,
    };

    // 3. Evaluate Augmented-Lagrangian lifted load b_al = f_load - K_AL u_lift (zero O(lambda) cancellation!).
    let mut b_al_x = vec![0.0_f64; nfx];
    let mut b_al_y = vec![0.0_f64; nfy];
    let mut b_al_z = vec![0.0_f64; nfz];
    evaluate_total_forces_v21(
        grid,
        &u_lift_x,
        &u_lift_y,
        &u_lift_z,
        &zero_vx,
        &zero_vy,
        &zero_vz,
        mag_src,
        None,
        false,
        ElasticStiffnessMode::AugmentedLagrangian,
        None,
        drives,
        &no_pml,
        &no_thermal,
        t_s,
        0.0,
        0,
        false,
        false,
        ghost_eps,
        bdf2_hist,
        pml_state,
        scratch,
        &mut b_al_x,
        &mut b_al_y,
        &mut b_al_z,
    )?;

    let mut div_ulift = vec![0.0_f64; nc];
    grid.compute_cell_divergence(&u_lift_x, &u_lift_y, &u_lift_z, &mut div_ulift);
    let div_ulift_norm = div_ulift.iter().fold(0.0_f64, |acc, &v| acc.hypot(v));

    let rhs_norm = b_al_x
        .iter()
        .chain(&b_al_y)
        .chain(&b_al_z)
        .fold(0.0_f64, |norm, &value| norm.hypot(value));
    if !rhs_norm.is_finite() {
        return Err(EngineError::new("non-finite quasistatic equilibrium load"));
    }
    if rhs_norm == 0.0 && div_ulift_norm == 0.0 {
        ux.copy_from_slice(&u_lift_x);
        uy.copy_from_slice(&u_lift_y);
        uz.copy_from_slice(&u_lift_z);
        cell_pressure.resize(nc, 0.0);
        cell_pressure.fill(0.0);
        *cell_pressure_valid = true;
        return Ok(QuasistaticSolveReport {
            iterations: 0,
            rel_residual: 0.0,
            abs_residual: 0.0,
            rhs_norm: 0.0,
            rbm_nullspace_dim: rbm_modes.len(),
            pin_dofs,
        });
    }

    // 4. Fredholm compatibility check against b_al (exact since q^T B^T p = 0 and q^T K_AL u_lift = 0).
    let mut component_norms = vec![0.0_f64; grid.n_components];
    for (faces, load) in [
        (&grid.faces_x, &b_al_x),
        (&grid.faces_y, &b_al_y),
        (&grid.faces_z, &b_al_z),
    ] {
        for (face, &force) in faces.iter().zip(load) {
            let component = free_face_component(grid, face);
            if component != usize::MAX {
                component_norms[component] = component_norms[component].hypot(force);
            }
        }
    }
    for (idx, mode) in rbm_modes.iter().enumerate() {
        let local_norm = component_norms[mode.component_id];
        let fredholm_tol = 1.0e-6 * local_norm + 1.0e-22;
        let proj = dot3(&mode.ux, &mode.uy, &mode.uz, &b_al_x, &b_al_y, &b_al_z);
        if !local_norm.is_finite() || !proj.is_finite() || proj.abs() > fredholm_tol {
            return Err(EngineError::new(format!(
                "quasistatic Fredholm compatibility violation on component {} (RBM mode {}): \
                 |q^T f| = {:.3e} > {:.3e} (||f|| = {:.3e}); add mechanical constraints or switch to elastodynamics",
                mode.component_id, idx, proj.abs(), fredholm_tol, local_norm
            )));
        }
    }
    project_out_rbm(&rbm_modes, &mut b_al_x, &mut b_al_y, &mut b_al_z);

    // 5. Initialize pressure (handling enclosed all-Dirichlet components cleanly) and homogeneous displacement w.
    let mut p_vec = if *cell_pressure_valid && cell_pressure.len() == nc {
        cell_pressure.clone()
    } else {
        vec![0.0_f64; nc]
    };
    if div_ulift_norm > 0.0 && !*cell_pressure_valid {
        let mut comp_has_free_ext = vec![false; grid.n_components];
        for faces in [&grid.faces_x, &grid.faces_y, &grid.faces_z] {
            for f in faces {
                if !f.active || f.is_dirichlet {
                    continue;
                }
                let ext = f.c_minus == usize::MAX || f.c_plus == usize::MAX;
                if ext {
                    let c = if f.c_minus != usize::MAX { f.c_minus } else { f.c_plus };
                    if c != usize::MAX && grid.cell_component[c] < grid.n_components {
                        comp_has_free_ext[grid.cell_component[c]] = true;
                    }
                }
            }
        }
        for comp in 0..grid.n_components {
            if comp_has_free_ext[comp] {
                continue;
            }
            let mut sum_div = 0.0_f64;
            let mut sum_inv_lam = 0.0_f64;
            for c in 0..nc {
                if grid.cell_component[c] == comp {
                    if let Some(mat) = grid.cell_material(c) {
                        sum_div += div_ulift[c];
                        sum_inv_lam += 1.0 / mat.lambda_split;
                    }
                }
            }
            if sum_inv_lam > 0.0 {
                let p_bar = -sum_div / sum_inv_lam;
                for c in 0..nc {
                    if grid.cell_component[c] == comp {
                        p_vec[c] = p_bar;
                    }
                }
            }
        }
    }

    let mut wx = vec![0.0_f64; nfx];
    let mut wy = vec![0.0_f64; nfy];
    let mut wz = vec![0.0_f64; nfz];
    for (i, info) in grid.faces_x.iter().enumerate() {
        if info.active && !info.is_dirichlet {
            wx[i] = ux[i];
        }
    }
    for (i, info) in grid.faces_y.iter().enumerate() {
        if info.active && !info.is_dirichlet {
            wy[i] = uy[i];
        }
    }
    for (i, info) in grid.faces_z.iter().enumerate() {
        if info.active && !info.is_dirichlet {
            wz[i] = uz[i];
        }
    }
    project_out_rbm(&rbm_modes, &mut wx, &mut wy, &mut wz);

    // 6. Jacobi preconditioner for well-conditioned K_AL.
    let (kdiag_x, kdiag_y, kdiag_z) =
        grid.approximate_stiffness_diagonal_mode(ElasticStiffnessMode::AugmentedLagrangian);
    let mut inv_dx = vec![0.0_f64; nfx];
    let mut inv_dy = vec![0.0_f64; nfy];
    let mut inv_dz = vec![0.0_f64; nfz];
    for (i, info) in grid.faces_x.iter().enumerate() {
        if info.active && !info.is_dirichlet && kdiag_x[i] > 1.0e-30 {
            inv_dx[i] = 1.0 / kdiag_x[i];
        }
    }
    for (i, info) in grid.faces_y.iter().enumerate() {
        if info.active && !info.is_dirichlet && kdiag_y[i] > 1.0e-30 {
            inv_dy[i] = 1.0 / kdiag_y[i];
        }
    }
    for (i, info) in grid.faces_z.iter().enumerate() {
        if info.active && !info.is_dirichlet && kdiag_z[i] > 1.0e-30 {
            inv_dz[i] = 1.0 / kdiag_z[i];
        }
    }

    let apply_precond = |rx: &[f64],
                         ry: &[f64],
                         rz: &[f64],
                         zx: &mut [f64],
                         zy: &mut [f64],
                         zz: &mut [f64]| {
        for i in 0..nfx {
            zx[i] = inv_dx[i] * rx[i];
        }
        for i in 0..nfy {
            zy[i] = inv_dy[i] * ry[i];
        }
        for i in 0..nfz {
            zz[i] = inv_dz[i] * rz[i];
        }
        project_out_rbm(&rbm_modes, zx, zy, zz);
    };

    let target_rtol = rtol.clamp(1.0e-15, 1.0e-3);
    let inner_rtol = (target_rtol * 0.05).clamp(1.0e-15, 1.0e-12);
    let max_pcg_per_sweep = max_iters.max(grid.total_face_dofs() * 2).max(200);
    let max_uzawa_sweeps = 256usize;

    let mut p_eff = vec![0.0_f64; nc];
    let mut div_u = vec![0.0_f64; nc];
    let mut bx_sw = vec![0.0_f64; nfx];
    let mut by_sw = vec![0.0_f64; nfy];
    let mut bz_sw = vec![0.0_f64; nfz];
    let mut rx = vec![0.0_f64; nfx];
    let mut ry = vec![0.0_f64; nfy];
    let mut rz = vec![0.0_f64; nfz];
    let mut zx = vec![0.0_f64; nfx];
    let mut zy = vec![0.0_f64; nfy];
    let mut zz = vec![0.0_f64; nfz];
    let mut px = vec![0.0_f64; nfx];
    let mut py = vec![0.0_f64; nfy];
    let mut pz = vec![0.0_f64; nfz];
    let mut kwx = vec![0.0_f64; nfx];
    let mut kwy = vec![0.0_f64; nfy];
    let mut kwz = vec![0.0_f64; nfz];
    let mut true_rx = vec![0.0_f64; nfx];
    let mut true_ry = vec![0.0_f64; nfy];
    let mut true_rz = vec![0.0_f64; nfz];
    let mut ghost_tmp = vec![0.0_f64; grid.ghost_edges.len()];

    let h_min = grid.cell_m[0].min(grid.cell_m[1]).min(grid.cell_m[2]).max(1.0e-30);
    let rhs_scale = rhs_norm
        .max(grid.mu_ref * (grid.vc / h_min) * div_ulift_norm)
        .max(1.0e-30);

    let mut total_iters = 0usize;
    let mut true_abs = f64::INFINITY;
    let mut true_rel = f64::INFINITY;

    // 7. Outer exact finite-lambda Augmented-Lagrangian Uzawa loop.
    for _sweep in 0..max_uzawa_sweeps {
        for c in 0..nc {
            if let Some(mat) = grid.cell_material(c) {
                p_eff[c] = (1.0 - mat.gamma_al / mat.lambda_split) * p_vec[c];
            } else {
                p_eff[c] = 0.0;
            }
        }
        bx_sw.copy_from_slice(&b_al_x);
        by_sw.copy_from_slice(&b_al_y);
        bz_sw.copy_from_slice(&b_al_z);
        add_cell_pressure_force(grid, &p_eff, 1.0, &mut bx_sw, &mut by_sw, &mut bz_sw);
        project_out_rbm(&rbm_modes, &mut bx_sw, &mut by_sw, &mut bz_sw);
        let sw_rhs_norm = norm3(&bx_sw, &by_sw, &bz_sw);

        if sw_rhs_norm > 1.0e-300 {
            if norm3(&wx, &wy, &wz) > 0.0 {
                apply_linear_stiffness_viscous_action_mode(
                    grid,
                    &wx,
                    &wy,
                    &wz,
                    1.0,
                    0.0,
                    mag_src,
                    ElasticStiffnessMode::AugmentedLagrangian,
                    scratch,
                    &mut ghost_tmp,
                    &mut kwx,
                    &mut kwy,
                    &mut kwz,
                )?;
                for i in 0..nfx {
                    rx[i] = bx_sw[i] - kwx[i];
                }
                for i in 0..nfy {
                    ry[i] = by_sw[i] - kwy[i];
                }
                for i in 0..nfz {
                    rz[i] = bz_sw[i] - kwz[i];
                }
                project_out_rbm(&rbm_modes, &mut rx, &mut ry, &mut rz);
                if norm3(&rx, &ry, &rz) > sw_rhs_norm {
                    wx.fill(0.0);
                    wy.fill(0.0);
                    wz.fill(0.0);
                    rx.copy_from_slice(&bx_sw);
                    ry.copy_from_slice(&by_sw);
                    rz.copy_from_slice(&bz_sw);
                }
            } else {
                rx.copy_from_slice(&bx_sw);
                ry.copy_from_slice(&by_sw);
                rz.copy_from_slice(&bz_sw);
            }

            if norm3(&rx, &ry, &rz) > inner_rtol * sw_rhs_norm {
                apply_precond(&rx, &ry, &rz, &mut zx, &mut zy, &mut zz);
                px.copy_from_slice(&zx);
                py.copy_from_slice(&zy);
                pz.copy_from_slice(&zz);
                let mut rz_dot = dot3(&rx, &ry, &rz, &zx, &zy, &zz);
                for _it in 1..=max_pcg_per_sweep {
                    total_iters += 1;
                    apply_linear_stiffness_viscous_action_mode(
                        grid,
                        &px,
                        &py,
                        &pz,
                        1.0,
                        0.0,
                        mag_src,
                        ElasticStiffnessMode::AugmentedLagrangian,
                        scratch,
                        &mut ghost_tmp,
                        &mut kwx,
                        &mut kwy,
                        &mut kwz,
                    )?;
                    project_out_rbm(&rbm_modes, &mut kwx, &mut kwy, &mut kwz);
                    let p_kp = dot3(&px, &py, &pz, &kwx, &kwy, &kwz);
                    if !p_kp.is_finite() || p_kp <= 1.0e-300 {
                        break;
                    }
                    let alpha = rz_dot / p_kp;
                    for i in 0..nfx {
                        wx[i] += alpha * px[i];
                        rx[i] -= alpha * kwx[i];
                    }
                    for i in 0..nfy {
                        wy[i] += alpha * py[i];
                        ry[i] -= alpha * kwy[i];
                    }
                    for i in 0..nfz {
                        wz[i] += alpha * pz[i];
                        rz[i] -= alpha * kwz[i];
                    }
                    project_out_rbm(&rbm_modes, &mut rx, &mut ry, &mut rz);
                    if norm3(&rx, &ry, &rz) <= inner_rtol * sw_rhs_norm {
                        break;
                    }
                    apply_precond(&rx, &ry, &rz, &mut zx, &mut zy, &mut zz);
                    let rz_new = dot3(&rx, &ry, &rz, &zx, &zy, &zz);
                    if !rz_new.is_finite() || rz_new <= 0.0 {
                        break;
                    }
                    let beta = rz_new / rz_dot.max(1.0e-300);
                    rz_dot = rz_new;
                    for i in 0..nfx {
                        px[i] = zx[i] + beta * px[i];
                    }
                    for i in 0..nfy {
                        py[i] = zy[i] + beta * py[i];
                    }
                    for i in 0..nfz {
                        pz[i] = zz[i] + beta * pz[i];
                    }
                }
            }
        }

        // Reconstruct u = u_lift + w, update pressure, and verify TRUE unscaled saddle residual!
        project_out_rbm(&rbm_modes, &mut wx, &mut wy, &mut wz);
        for i in 0..nfx {
            ux[i] = u_lift_x[i] + wx[i];
        }
        for i in 0..nfy {
            uy[i] = u_lift_y[i] + wy[i];
        }
        for i in 0..nfz {
            uz[i] = u_lift_z[i] + wz[i];
        }
        grid.compute_cell_divergence(ux, uy, uz, &mut div_u);

        let mut rp_err2 = 0.0_f64;
        let mut rp_scale2 = 0.0_f64;
        for c in 0..nc {
            if let Some(mat) = grid.cell_material(c) {
                let p_new = p_eff[c] - mat.gamma_al * div_u[c];
                p_vec[c] = p_new;
                let rp = p_new / mat.lambda_split + div_u[c];
                rp_err2 += rp * rp;
                let s_c = (p_new / mat.mu_eff).abs().max(div_u[c].abs());
                rp_scale2 += s_c * s_c;
            } else {
                p_vec[c] = 0.0;
            }
        }
        // Characteristic strain norm floor prevents 0/0 on traceless/isochoric free-body solves
        // where exact p == 0 and div(u) == 0 (matches MklPardisoElasticSolver & elastic_cudss_solver).
        let u_norm = norm3(ux, uy, uz);
        let eps_norm_floor = (rhs_scale / ((grid.vc / h_min) * grid.mu_ref.max(1.0)))
            .max(u_norm / h_min);
        let rp_scale = rp_scale2.sqrt();
        let rp_denom = if rp_scale <= 1.0e-6 * eps_norm_floor {
            eps_norm_floor
        } else {
            rp_scale
        }
        .max(1.0e-30);
        let rel_p = if rp_err2 == 0.0 {
            0.0
        } else {
            rp_err2.sqrt() / rp_denom
        };

        evaluate_total_forces_v21(
            grid,
            ux,
            uy,
            uz,
            &zero_vx,
            &zero_vy,
            &zero_vz,
            mag_src,
            None,
            false,
            ElasticStiffnessMode::Reduced,
            Some(&p_vec),
            drives,
            &no_pml,
            &no_thermal,
            t_s,
            0.0,
            0,
            false,
            false,
            ghost_eps,
            bdf2_hist,
            pml_state,
            scratch,
            &mut true_rx,
            &mut true_ry,
            &mut true_rz,
        )?;
        true_abs = norm3(&true_rx, &true_ry, &true_rz);
        let rel_u = true_abs / rhs_scale;
        true_rel = rel_u.max(rel_p);
        if true_rel.is_finite() && true_rel <= target_rtol {
            break;
        }
    }

    cell_pressure.resize(nc, 0.0);
    cell_pressure.copy_from_slice(&p_vec);
    *cell_pressure_valid = true;

    if !true_rel.is_finite() || true_rel > target_rtol {
        return Err(EngineError::new(format!(
            "quasistatic mixed u-p Uzawa failed to converge: true_rel_res={true_rel:.3e} > target {target_rtol:.3e} \
             after {total_iters} inner PCG iterations (rbm_dim={})",
            rbm_modes.len()
        )));
    }

    Ok(QuasistaticSolveReport {
        iterations: total_iters,
        rel_residual: true_rel,
        abs_residual: true_abs,
        rhs_norm,
        rbm_nullspace_dim: rbm_modes.len(),
        pin_dofs,
    })
}

/// Primal quasistatic equilibrium solver (bit-exact for compressible / non-mixed problems).
#[allow(clippy::too_many_arguments)]
fn solve_quasistatic_equilibrium_primal_src(
    grid: &StaggeredVirieuxGrid,
    ux: &mut [f64],
    uy: &mut [f64],
    uz: &mut [f64],
    vx: &mut [f64],
    vy: &mut [f64],
    vz: &mut [f64],
    ghost_eps: &mut Vec<f64>,
    bdf2_hist: &mut Bdf2SurfaceHistory,
    pml_state: &mut AdeCfsPmlState,
    scratch: &mut ForceEvalScratch,
    mag_src: MechanicalMagneticSource<'_>,
    drives: &AcousticDriveEvaluator,
    pml: &AdeCfsPmlEngine,
    _thermal: &ThermalMechanicalBath,
    t_s: f64,
    rtol: f64,
    max_iters: usize,
) -> Result<QuasistaticSolveReport, EngineError> {
    let nfx = grid.n_fx;
    let nfy = grid.n_fy;
    let nfz = grid.n_fz;
    let is_ps2d = grid.layout == FdmMechanicalLayoutIR::PlaneStress2D;
    let zero_vx = vec![0.0_f64; nfx];
    let zero_vy = vec![0.0_f64; nfy];
    let zero_vz = vec![0.0_f64; nfz];

    // Zero velocities (quasistatic inertia is neglected).
    vx.fill(0.0);
    vy.fill(0.0);
    vz.fill(0.0);

    // 1. Discover exact per-component RBM nullspace & check static rotational PSD stability.
    let (rbm_modes, pin_dofs) = build_rbm_nullspace_src(grid, mag_src, scratch)?;

    // 2. Lift inhomogeneous Dirichlet values: `u_lift` has `dirichlet_value` on Dirichlet faces, `0` on free faces.
    let mut u_lift_x = vec![0.0_f64; nfx];
    let mut u_lift_y = vec![0.0_f64; nfy];
    let mut u_lift_z = vec![0.0_f64; nfz];
    for (i, info) in grid.faces_x.iter().enumerate() {
        if info.active && info.is_dirichlet {
            u_lift_x[i] = info.dirichlet_value;
        }
    }
    for (i, info) in grid.faces_y.iter().enumerate() {
        if info.active && info.is_dirichlet {
            u_lift_y[i] = info.dirichlet_value;
        }
    }
    if !is_ps2d {
        for (i, info) in grid.faces_z.iter().enumerate() {
            if info.active && info.is_dirichlet {
                u_lift_z[i] = info.dirichlet_value;
            }
        }
    }

    // 3. Evaluate RHS `b = F_tot(u_lift) = f_mel(m) + f_ext(t) - K u_lift` (no PML/thermal in quasistatic).
    let no_pml = AdeCfsPmlEngine {
        enabled: false,
        axes: pml.axes.clone(),
    };
    let no_thermal = ThermalMechanicalBath {
        enabled: false,
        temperature_k: 0.0,
        seed: 0,
        mat_eta_cholesky: Vec::new(),
        has_kv_noise: false,
    };
    let mut bx = vec![0.0_f64; nfx];
    let mut by = vec![0.0_f64; nfy];
    let mut bz = vec![0.0_f64; nfz];
    evaluate_total_forces_ex(
        grid,
        &u_lift_x,
        &u_lift_y,
        &u_lift_z,
        &zero_vx,
        &zero_vy,
        &zero_vz,
        mag_src,
        drives,
        &no_pml,
        &no_thermal,
        t_s,
        0.0,
        0,
        false,
        false,
        ghost_eps,
        bdf2_hist,
        pml_state,
        scratch,
        &mut bx,
        &mut by,
        &mut bz,
    )?;

    let rhs_norm = bx.iter().chain(&by).chain(&bz).fold(0.0_f64, |norm, &value| norm.hypot(value));
    if !rhs_norm.is_finite() {
        return Err(EngineError::new("non-finite quasistatic equilibrium load"));
    }
    let stress_force_scale = {
        let ax = grid.cell_m[1] * grid.cell_m[2];
        let ay = grid.cell_m[0] * grid.cell_m[2];
        let az = grid.cell_m[0] * grid.cell_m[1];
        let mut sum_sq = 0.0_f64;
        for (c, &mid) in grid.material_id_mask.iter().enumerate() {
            if mid != 0 {
                let s = scratch.cell_sigma_norm[c];
                sum_sq += (s[0] * ax).powi(2) + (s[1] * ay).powi(2) + (s[2] * az).powi(2);
            }
        }
        sum_sq.sqrt()
    };
    if rhs_norm == 0.0 || (stress_force_scale > 0.0 && rhs_norm <= 1.0e-13 * stress_force_scale) {
        ux.copy_from_slice(&u_lift_x);
        uy.copy_from_slice(&u_lift_y);
        uz.copy_from_slice(&u_lift_z);
        return Ok(QuasistaticSolveReport {
            iterations: 0,
            rel_residual: if stress_force_scale > 0.0 {
                rhs_norm / stress_force_scale
            } else {
                0.0
            },
            abs_residual: rhs_norm,
            rhs_norm,
            rbm_nullspace_dim: rbm_modes.len(),
            pin_dofs,
        });
    }

    // 4. Fredholm compatibility check: `|q_k^T b| <= tol * ||b||` for every RBM mode on every free component!
    let mut component_norms = vec![0.0_f64; grid.n_components];
    for (faces, load) in [(&grid.faces_x, &bx), (&grid.faces_y, &by), (&grid.faces_z, &bz)] {
        for (face, &force) in faces.iter().zip(load) {
            let component = free_face_component(grid, face);
            if component != usize::MAX {
                component_norms[component] = component_norms[component].hypot(force);
            }
        }
    }
    for (idx, mode) in rbm_modes.iter().enumerate() {
        let local_norm = component_norms[mode.component_id];
        let fredholm_tol = 1.0e-6 * local_norm + 1.0e-22;
        let proj = dot3(&mode.ux, &mode.uy, &mode.uz, &bx, &by, &bz);
        if !local_norm.is_finite() || !proj.is_finite() || proj.abs() > fredholm_tol {
            return Err(EngineError::new(format!(
                "quasistatic Fredholm compatibility violation on component {} (RBM mode {}): \
                 |q^T f| = {:.3e} > {:.3e} (||f|| = {:.3e}); add mechanical constraints or switch to elastodynamics",
                mode.component_id, idx, proj.abs(), fredholm_tol, local_norm
            )));
        }
    }
    project_out_rbm(&rbm_modes, &mut bx, &mut by, &mut bz);

    // 5. Initial guess for homogeneous part `w = u - u_lift`: warm-start projected onto ker(K)^perp.
    let mut wx = vec![0.0_f64; nfx];
    let mut wy = vec![0.0_f64; nfy];
    let mut wz = vec![0.0_f64; nfz];
    for (i, info) in grid.faces_x.iter().enumerate() {
        if info.active && !info.is_dirichlet {
            wx[i] = ux[i];
        }
    }
    for (i, info) in grid.faces_y.iter().enumerate() {
        if info.active && !info.is_dirichlet {
            wy[i] = uy[i];
        }
    }
    if !is_ps2d {
        for (i, info) in grid.faces_z.iter().enumerate() {
            if info.active && !info.is_dirichlet {
                wz[i] = uz[i];
            }
        }
    }
    project_out_rbm(&rbm_modes, &mut wx, &mut wy, &mut wz);

    // Build Jacobi preconditioner `inv_d = 1 / diag(K)`.
    let (kdiag_x, kdiag_y, kdiag_z) = grid.approximate_stiffness_diagonal();
    let mut inv_dx = vec![0.0_f64; nfx];
    let mut inv_dy = vec![0.0_f64; nfy];
    let mut inv_dz = vec![0.0_f64; nfz];
    for (i, info) in grid.faces_x.iter().enumerate() {
        if info.active && !info.is_dirichlet && kdiag_x[i] > 1.0e-30 {
            inv_dx[i] = 1.0 / kdiag_x[i];
        }
    }
    for (i, info) in grid.faces_y.iter().enumerate() {
        if info.active && !info.is_dirichlet && kdiag_y[i] > 1.0e-30 {
            inv_dy[i] = 1.0 / kdiag_y[i];
        }
    }
    if !is_ps2d {
        for (i, info) in grid.faces_z.iter().enumerate() {
            if info.active && !info.is_dirichlet && kdiag_z[i] > 1.0e-30 {
                inv_dz[i] = 1.0 / kdiag_z[i];
            }
        }
    }

    // Initial residual r = b - K w (fallback to w = 0 if warm start has larger residual).
    let mut rx = vec![0.0_f64; nfx];
    let mut ry = vec![0.0_f64; nfy];
    let mut rz = vec![0.0_f64; nfz];
    let mut kwx = vec![0.0_f64; nfx];
    let mut kwy = vec![0.0_f64; nfy];
    let mut kwz = vec![0.0_f64; nfz];
    let mut ghost_tmp = vec![0.0_f64; grid.ghost_edges.len()];

    if norm3(&wx, &wy, &wz) > 0.0 {
        apply_linear_stiffness_viscous_action_src(
            grid,
            &wx,
            &wy,
            &wz,
            1.0,
            0.0,
            mag_src,
            scratch,
            &mut ghost_tmp,
            &mut kwx,
            &mut kwy,
            &mut kwz,
        )?;
        for i in 0..nfx {
            rx[i] = bx[i] - kwx[i];
        }
        for i in 0..nfy {
            ry[i] = by[i] - kwy[i];
        }
        for i in 0..nfz {
            rz[i] = bz[i] - kwz[i];
        }
        project_out_rbm(&rbm_modes, &mut rx, &mut ry, &mut rz);
        if norm3(&rx, &ry, &rz) > rhs_norm {
            wx.fill(0.0);
            wy.fill(0.0);
            wz.fill(0.0);
            rx.copy_from_slice(&bx);
            ry.copy_from_slice(&by);
            rz.copy_from_slice(&bz);
        }
    } else {
        rx.copy_from_slice(&bx);
        ry.copy_from_slice(&by);
        rz.copy_from_slice(&bz);
    }

    // 6. Symmetric nullspace-projected PCG loop: preconditioner `P * D^-1 * P` is strictly SPD on ker(K)^perp!
    let mut zx = vec![0.0_f64; nfx];
    let mut zy = vec![0.0_f64; nfy];
    let mut zz = vec![0.0_f64; nfz];
    let apply_precond = |rx: &[f64],
                         ry: &[f64],
                         rz: &[f64],
                         zx: &mut [f64],
                         zy: &mut [f64],
                         zz: &mut [f64]| {
        for i in 0..nfx {
            zx[i] = inv_dx[i] * rx[i];
        }
        for i in 0..nfy {
            zy[i] = inv_dy[i] * ry[i];
        }
        if !is_ps2d {
            for i in 0..nfz {
                zz[i] = inv_dz[i] * rz[i];
            }
        } else {
            zz.fill(0.0);
        }
        project_out_rbm(&rbm_modes, zx, zy, zz);
    };

    let target_rtol = rtol.clamp(1.0e-15, 1.0e-3);
    let dof_mult = if grid.piezo.is_some() { 8 } else { 2 };
    let max_pcg_iters = max_iters.max(grid.total_face_dofs() * dof_mult).max(200);
    let init_rel_res = norm3(&rx, &ry, &rz) / rhs_norm;
    let mut iters = 0usize;

    const MAX_PCG_RESTARTS: usize = 8;
    let mut restarts = 0usize;
    let mut true_rx = vec![0.0_f64; nfx];
    let mut true_ry = vec![0.0_f64; nfy];
    let mut true_rz = vec![0.0_f64; nfz];
    let mut verified_true: Option<(f64, f64)> = None;

    if init_rel_res > target_rtol {
        apply_precond(&rx, &ry, &rz, &mut zx, &mut zy, &mut zz);
        let mut px = zx.clone();
        let mut py = zy.clone();
        let mut pz = zz.clone();
        let mut rz_dot = dot3(&rx, &ry, &rz, &zx, &zy, &zz);

        for it in 1..=max_pcg_iters {
            iters = it;
            apply_linear_stiffness_viscous_action_src(
                grid,
                &px,
                &py,
                &pz,
                1.0,
                0.0,
                mag_src,
                scratch,
                &mut ghost_tmp,
                &mut kwx,
                &mut kwy,
                &mut kwz,
            )?;
            project_out_rbm(&rbm_modes, &mut kwx, &mut kwy, &mut kwz);

            let p_kp = dot3(&px, &py, &pz, &kwx, &kwy, &kwz);
            let mut trigger_check = !p_kp.is_finite() || p_kp <= 1.0e-300;
            if !trigger_check {
                let alpha = rz_dot / p_kp;
                for i in 0..nfx {
                    wx[i] += alpha * px[i];
                    rx[i] -= alpha * kwx[i];
                }
                for i in 0..nfy {
                    wy[i] += alpha * py[i];
                    ry[i] -= alpha * kwy[i];
                }
                if !is_ps2d {
                    for i in 0..nfz {
                        wz[i] += alpha * pz[i];
                        rz[i] -= alpha * kwz[i];
                    }
                }
                // Re-project residual every iteration to suppress roundoff drift into ker(K).
                project_out_rbm(&rbm_modes, &mut rx, &mut ry, &mut rz);

                let rel_res = norm3(&rx, &ry, &rz) / rhs_norm;
                if rel_res <= target_rtol {
                    trigger_check = true;
                }
            }

            if !trigger_check {
                apply_precond(&rx, &ry, &rz, &mut zx, &mut zy, &mut zz);
                let rz_new = dot3(&rx, &ry, &rz, &zx, &zy, &zz);
                if rz_new.is_finite() && rz_new > 0.0 {
                    let beta = rz_new / rz_dot.max(1.0e-300);
                    rz_dot = rz_new;
                    for i in 0..nfx {
                        px[i] = zx[i] + beta * px[i];
                    }
                    for i in 0..nfy {
                        py[i] = zy[i] + beta * py[i];
                    }
                    if !is_ps2d {
                        for i in 0..nfz {
                            pz[i] = zz[i] + beta * pz[i];
                        }
                    }
                    continue;
                }
            }

            // Verify TRUE residual before exiting; if the recursively updated residual drifted
            // below `target_rtol` while `||F_tot(u_lift + w)|| / ||b|| > target_rtol`, perform
            // a residual-replacement PCG restart to polish the true residual below `target_rtol`.
            project_out_rbm(&rbm_modes, &mut wx, &mut wy, &mut wz);
            for i in 0..nfx {
                ux[i] = u_lift_x[i] + wx[i];
            }
            for i in 0..nfy {
                uy[i] = u_lift_y[i] + wy[i];
            }
            if !is_ps2d {
                for i in 0..nfz {
                    uz[i] = u_lift_z[i] + wz[i];
                }
            } else {
                uz.fill(0.0);
            }
            evaluate_total_forces_ex(
                grid,
                ux,
                uy,
                uz,
                &zero_vx,
                &zero_vy,
                &zero_vz,
                mag_src,
                drives,
                &no_pml,
                &no_thermal,
                t_s,
                0.0,
                0,
                false,
                false,
                ghost_eps,
                bdf2_hist,
                pml_state,
                scratch,
                &mut true_rx,
                &mut true_ry,
                &mut true_rz,
            )?;
            let true_abs = norm3(&true_rx, &true_ry, &true_rz);
            let true_rel = true_abs / rhs_norm;
            if true_rel.is_finite() && true_rel <= target_rtol {
                verified_true = Some((true_abs, true_rel));
                break;
            }
            if restarts >= MAX_PCG_RESTARTS || it == max_pcg_iters {
                verified_true = Some((true_abs, true_rel));
                break;
            }
            restarts += 1;
            rx.copy_from_slice(&true_rx);
            ry.copy_from_slice(&true_ry);
            rz.copy_from_slice(&true_rz);
            project_out_rbm(&rbm_modes, &mut rx, &mut ry, &mut rz);
            apply_precond(&rx, &ry, &rz, &mut zx, &mut zy, &mut zz);
            px.copy_from_slice(&zx);
            py.copy_from_slice(&zy);
            pz.copy_from_slice(&zz);
            rz_dot = dot3(&rx, &ry, &rz, &zx, &zy, &zz);
            if !rz_dot.is_finite() || rz_dot <= 0.0 {
                verified_true = Some((true_abs, true_rel));
                break;
            }
        }
    }

    // 7. Reconstruct full displacement `u = u_lift + w` (projected onto ker(K)^perp) and verify TRUE residual!
    let (mut true_abs, mut true_rel) = if let Some(verified) = verified_true {
        verified
    } else {
        project_out_rbm(&rbm_modes, &mut wx, &mut wy, &mut wz);
        for i in 0..nfx {
            ux[i] = u_lift_x[i] + wx[i];
        }
        for i in 0..nfy {
            uy[i] = u_lift_y[i] + wy[i];
        }
        if !is_ps2d {
            for i in 0..nfz {
                uz[i] = u_lift_z[i] + wz[i];
            }
        } else {
            uz.fill(0.0);
        }

        evaluate_total_forces_ex(
            grid,
            ux,
            uy,
            uz,
            &zero_vx,
            &zero_vy,
            &zero_vz,
            mag_src,
            drives,
            &no_pml,
            &no_thermal,
            t_s,
            0.0,
            0,
            false,
            false,
            ghost_eps,
            bdf2_hist,
            pml_state,
            scratch,
            &mut true_rx,
            &mut true_ry,
            &mut true_rz,
        )?;
        let true_abs = norm3(&true_rx, &true_ry, &true_rz);
        let true_rel = true_abs / rhs_norm;
        (true_abs, true_rel)
    };

    // 7b. Right-preconditioned restarted GMRES(60) polish when PCG stalls on weakly
    // non-symmetric boundary-ghost coupled operators (e.g., anisotropic trigonal piezoelectric
    // traction-free faces with floating electrodes). Preserves exact target_rtol without relaxation.
    if (!true_rel.is_finite() || true_rel > target_rtol) && true_abs.is_finite() {
        const GMRES_M: usize = 60;
        const GMRES_RESTARTS: usize = 6;
        let nd_z = if is_ps2d { 0 } else { nfz };
        let nd = nfx + nfy + nd_z;
        let pack = |ax: &[f64], ay: &[f64], az: &[f64]| -> Vec<f64> {
            let mut v = Vec::with_capacity(nd);
            v.extend_from_slice(ax);
            v.extend_from_slice(ay);
            if !is_ps2d {
                v.extend_from_slice(az);
            }
            v
        };
        let mut vx_tmp = vec![0.0_f64; nfx];
        let mut vy_tmp = vec![0.0_f64; nfy];
        let mut vz_tmp = vec![0.0_f64; nfz];

        for _restart in 0..GMRES_RESTARTS {
            project_out_rbm(&rbm_modes, &mut true_rx, &mut true_ry, &mut true_rz);
            let beta0 = norm3(&true_rx, &true_ry, &true_rz);
            if !beta0.is_finite() || beta0 == 0.0 || beta0 / rhs_norm <= target_rtol {
                break;
            }
            let mut basis_v: Vec<Vec<f64>> = Vec::with_capacity(GMRES_M + 1);
            let mut basis_z: Vec<Vec<f64>> = Vec::with_capacity(GMRES_M);
            let mut v0 = pack(&true_rx, &true_ry, &true_rz);
            let inv_b0 = 1.0 / beta0;
            for x in &mut v0 {
                *x *= inv_b0;
            }
            basis_v.push(v0);

            let mut h = vec![vec![0.0_f64; GMRES_M]; GMRES_M + 1];
            let mut cs = vec![0.0_f64; GMRES_M];
            let mut sn = vec![0.0_f64; GMRES_M];
            let mut g = vec![0.0_f64; GMRES_M + 1];
            g[0] = beta0;

            let mut k_used = 0usize;
            for j in 0..GMRES_M {
                iters += 1;
                let vj = &basis_v[j];
                vx_tmp.copy_from_slice(&vj[0..nfx]);
                vy_tmp.copy_from_slice(&vj[nfx..nfx + nfy]);
                if !is_ps2d {
                    vz_tmp.copy_from_slice(&vj[nfx + nfy..nd]);
                } else {
                    vz_tmp.fill(0.0);
                }
                apply_precond(&vx_tmp, &vy_tmp, &vz_tmp, &mut zx, &mut zy, &mut zz);
                basis_z.push(pack(&zx, &zy, &zz));

                apply_linear_stiffness_viscous_action_src(
                    grid,
                    &zx,
                    &zy,
                    &zz,
                    1.0,
                    0.0,
                    mag_src,
                    scratch,
                    &mut ghost_tmp,
                    &mut kwx,
                    &mut kwy,
                    &mut kwz,
                )?;
                project_out_rbm(&rbm_modes, &mut kwx, &mut kwy, &mut kwz);
                let mut w_vec = pack(&kwx, &kwy, &kwz);

                // Two-pass Modified Gram-Schmidt for machine-precision Krylov orthogonality.
                for _pass in 0..2 {
                    for i in 0..=j {
                        let vi = &basis_v[i];
                        let mut dot = 0.0_f64;
                        for t in 0..nd {
                            dot += vi[t] * w_vec[t];
                        }
                        h[i][j] += dot;
                        for t in 0..nd {
                            w_vec[t] -= dot * vi[t];
                        }
                    }
                }
                let h_next = w_vec.iter().fold(0.0_f64, |acc, &val| acc.hypot(val));
                h[j + 1][j] = h_next;

                for i in 0..j {
                    let temp = cs[i] * h[i][j] + sn[i] * h[i + 1][j];
                    h[i + 1][j] = -sn[i] * h[i][j] + cs[i] * h[i + 1][j];
                    h[i][j] = temp;
                }
                let r_giv = h[j][j].hypot(h[j + 1][j]);
                if r_giv > 0.0 {
                    cs[j] = h[j][j] / r_giv;
                    sn[j] = h[j + 1][j] / r_giv;
                    h[j][j] = r_giv;
                    h[j + 1][j] = 0.0;
                    let g_next = -sn[j] * g[j];
                    g[j] = cs[j] * g[j];
                    g[j + 1] = g_next;
                }
                k_used = j + 1;
                if g[j + 1].abs() / rhs_norm <= target_rtol * 0.25 || h_next <= 1.0e-30 * beta0 {
                    break;
                }
                let inv_h = 1.0 / h_next;
                for x in &mut w_vec {
                    *x *= inv_h;
                }
                basis_v.push(w_vec);
            }

            // Upper-triangular back-substitution H[0..k_used, 0..k_used] * y = g[0..k_used].
            let mut y = vec![0.0_f64; k_used];
            for i in (0..k_used).rev() {
                let mut sum = g[i];
                for j in (i + 1)..k_used {
                    sum -= h[i][j] * y[j];
                }
                y[i] = if h[i][i].abs() > 1.0e-300 { sum / h[i][i] } else { 0.0 };
            }
            for j in 0..k_used {
                let yj = y[j];
                let zj = &basis_z[j];
                for i in 0..nfx {
                    wx[i] += yj * zj[i];
                }
                for i in 0..nfy {
                    wy[i] += yj * zj[nfx + i];
                }
                if !is_ps2d {
                    for i in 0..nfz {
                        wz[i] += yj * zj[nfx + nfy + i];
                    }
                }
            }
            project_out_rbm(&rbm_modes, &mut wx, &mut wy, &mut wz);
            for i in 0..nfx {
                ux[i] = u_lift_x[i] + wx[i];
            }
            for i in 0..nfy {
                uy[i] = u_lift_y[i] + wy[i];
            }
            if !is_ps2d {
                for i in 0..nfz {
                    uz[i] = u_lift_z[i] + wz[i];
                }
            } else {
                uz.fill(0.0);
            }
            evaluate_total_forces_ex(
                grid,
                ux,
                uy,
                uz,
                &zero_vx,
                &zero_vy,
                &zero_vz,
                mag_src,
                drives,
                &no_pml,
                &no_thermal,
                t_s,
                0.0,
                0,
                false,
                false,
                ghost_eps,
                bdf2_hist,
                pml_state,
                scratch,
                &mut true_rx,
                &mut true_ry,
                &mut true_rz,
            )?;
            true_abs = norm3(&true_rx, &true_ry, &true_rz);
            true_rel = true_abs / rhs_norm;
            if true_rel.is_finite() && true_rel <= target_rtol {
                break;
            }
        }
    }

    if !true_rel.is_finite() || true_rel > target_rtol {
        return Err(EngineError::new(format!(
            "quasistatic PCG failed to converge: true_rel_res={true_rel:.3e} > target {target_rtol:.3e} \
             after {iters} iterations (rbm_dim={})",
            rbm_modes.len()
        )));
    }

    Ok(QuasistaticSolveReport {
        iterations: iters,
        rel_residual: true_rel,
        abs_residual: true_abs,
        rhs_norm,
        rbm_nullspace_dim: rbm_modes.len(),
        pin_dofs,
    })
}

#[cfg(test)]
mod tests {
    use fullmag_ir::{
        AnisotropyReferenceIR, FdmElastodynamicsPlanIR, FdmMechanicalLayoutIR,
        FdmMechanicalModeIR, FdmMechanicalSolverKindIR, GridDimensions, MagnetostrictionLawIR,
        MechanicalBoundaryConditionIR, MechanicalDampingIR, ResolvedElasticMaterialPlanIR,
        ResolvedFdmMechanicalBcPlanIR,
    };

    use super::super::staggered_grid::{
        kelvin_mandel_spectral_norm, symmetric_eigenvalues_6x6, CellMagneticAnisotropy,
    };
    use super::super::FdmCpuElastodynamicsEngine;

    fn mat6_to_upper21(m: &[[f64; 6]; 6]) -> [f64; 21] {
        let mut out = [0.0_f64; 21];
        let mut k = 0;
        for i in 0..6 {
            for j in i..6 {
                out[k] = m[i][j];
                k += 1;
            }
        }
        out
    }

    fn isotropic_mat6(e_young: f64, nu: f64) -> [[f64; 6]; 6] {
        let lam = e_young * nu / ((1.0 + nu) * (1.0 - 2.0 * nu));
        let mu = e_young / (2.0 * (1.0 + nu));
        [
            [lam + 2.0 * mu, lam, lam, 0.0, 0.0, 0.0],
            [lam, lam + 2.0 * mu, lam, 0.0, 0.0, 0.0],
            [lam, lam, lam + 2.0 * mu, 0.0, 0.0, 0.0],
            [0.0, 0.0, 0.0, mu, 0.0, 0.0],
            [0.0, 0.0, 0.0, 0.0, mu, 0.0],
            [0.0, 0.0, 0.0, 0.0, 0.0, mu],
        ]
    }

    fn make_mat(
        material_id: u16,
        object_id: &str,
        is_fm: bool,
        rho: f64,
        c_lab: &[[f64; 6]; 6],
        law: Option<MagnetostrictionLawIR>,
    ) -> ResolvedElasticMaterialPlanIR {
        let eigs = symmetric_eigenvalues_6x6(*c_lab);
        let min_eig = eigs.iter().copied().fold(f64::INFINITY, f64::min);
        let km = kelvin_mandel_spectral_norm(c_lab);
        let v_max = (km / rho).sqrt();
        ResolvedElasticMaterialPlanIR {
            material_id,
            object_id: object_id.to_string(),
            geometry_name: object_id.to_string(),
            is_ferromagnet: is_fm,
            density_kg_m3: rho,
            stiffness_voigt_lab_upper_pa: mat6_to_upper21(c_lab),
            crystal_rotation_so3: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            theta_c: 1.0,
            interface_stabilizer_active: false,
            stiffness_min_eigenvalue_pa: min_eig,
            kelvin_mandel_stiffness_norm_pa: km,
            v_max_m_s: v_max,
            v_max_kelvin_mandel_upper_m_s: v_max,
            nu_max_m2_s: 0.0,
            alpha_z: 1.0,
            alpha_kv_z: 2.0,
            damping: MechanicalDampingIR::None,
            nu_eff: 0.3,
            magnetostriction_law: law,
            include_lattice_rotation: false,
            anisotropy_reference: AnisotropyReferenceIR::Clamped,
            delta_kc1_ms_j_m3: 0.0,
            thermal_bath_enabled: false,
            include_shape_rotation: false,
            shape_normal: [0.0, 0.0, 1.0],
            include_barnett_gyromagnetic: false,
            kinematics: fullmag_ir::ElasticKinematicsIR::SmallStrain,
            constitutive_model: fullmag_ir::FiniteStrainConstitutiveModelIR::SaintVenantKirchhoff,
            piezoelectric: None,
        }
    }

    #[test]
    fn quasistatic_pcg_restarts_residual_to_meet_tight_true_rtol_on_bilayer() {
        // Ni/Al bilayer with clamped base matching Gate G2, solved to strict 1e-14 true residual.
        let nx = 2u32;
        let ny = 2u32;
        let nz_al = 8u32;
        let nz_ni = 4u32;
        let nz = nz_al + nz_ni;
        let n = (nx * ny * nz) as usize;
        let mut mask = vec![1u16; n];
        for k in nz_al..nz {
            for j in 0..ny {
                for i in 0..nx {
                    let idx = (i + nx * (j + ny * k)) as usize;
                    mask[idx] = 2;
                }
            }
        }
        let c_al = isotropic_mat6(70.0e9, 0.34);
        let c_ni = isotropic_mat6(200.0e9, 0.31);
        let b_iso = -3.0 * 34.0e-6 * (200.0e9 / (2.0 * (1.0 + 0.31)));
        let plan = FdmElastodynamicsPlanIR {
            mode: FdmMechanicalModeIR::Quasistatic,
            layout: FdmMechanicalLayoutIR::Virieux3d,
            requested_linear_solver: FdmMechanicalSolverKindIR::Auto,
            resolved_linear_solver: FdmMechanicalSolverKindIR::Auto,
            mech_grid: GridDimensions { cells: [nx, ny, nz] },
            mech_origin_m: [0.0, 0.0, 0.0],
            mech_cell_m: [20.0e-9, 20.0e-9, 5.0e-9],
            mag_subgrid_offset: [0, 0, 0],
            material_id_mask: mask,
            has_air_voids: false,
            stationary_magnetic_materials: Vec::new(),
            materials_voigt_lab: vec![
                make_mat(1, "al", false, 2700.0, &c_al, None),
                make_mat(
                    2,
                    "ni",
                    true,
                    8900.0,
                    &c_ni,
                    Some(MagnetostrictionLawIR::Cubic {
                        name: "ni_mel".to_string(),
                        b1: b_iso,
                        b2: b_iso,
                    }),
                ),
            ],
            interface_cell_thetas: Vec::new(),
            boundary_conditions: vec![ResolvedFdmMechanicalBcPlanIR {
                object_id: Some("al".to_string()),
                surface: "z-".to_string(),
                bc: MechanicalBoundaryConditionIR::Clamped {
                    surface: "z-".to_string(),
                },
            }],
            acoustic_drives: Vec::new(),
            loads: Vec::new(),
            include_lattice_rotation: false,
            thermal_temperature_k: 0.0,
            thermal_rng_seed: 1,
            hht_alpha: -0.05,
            cfl_safety: 0.85,
            dt_explicit_cfl_s: 0.0,
            dt_imex_z_cfl_s: 0.0,
            v_imex_m_s: 1.0,
            subcycle_ratio_k: 1,
            free_component_count: 0,
            expected_rbm_nullspace_dim: 0,
            max_picard_iterations: Some(500),
            picard_tolerance: Some(1.0e-14),
            mechanical_dt: None,
            absorbing_layers: Vec::new(),
            use_mixed_up_incompressible: false,
            mechanical_interfaces: Vec::new(),
            kinematics: fullmag_ir::ElasticKinematicsIR::SmallStrain,
            nonlinear_solver: None,
            has_piezoelectricity: false,
            electric_bcs: Vec::new(),
            floating_electrode_count: 0,
            unpinned_piezo_component_count: 0,
        };
        let mut engine = FdmCpuElastodynamicsEngine::new(&plan, [true, true, false])
            .expect("bilayer engine should construct");
        let mut state = engine.initial_state();
        let m = vec![[1.0_f64, 0.0, 0.0]; n];
        let ani = vec![CellMagneticAnisotropy::default(); n];
        let report = engine
            .solve_quasistatic(&mut state, Some(&m), Some(&ani), 0.0)
            .expect("quasistatic PCG must converge to 1e-14 true residual via residual-replacement restart");
        assert!(
            report.rel_residual <= 1.0e-14,
            "expected true_rel <= 1e-14, got {:.3e}",
            report.rel_residual
        );
    }
}
