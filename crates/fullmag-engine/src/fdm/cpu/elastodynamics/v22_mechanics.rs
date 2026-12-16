//! Track B2 (v2.2) FDM CPU Reference Mechanics Extensions:
//!   - Pillar 2: Compliant Schoenberg Linear-Slip Acoustic Interfaces
//!     (exact split normal face DOFs `u_alpha^-` / `u_alpha^+`, continuous traction,
//!      exact series-spring compliance / tangential slip DOFs, passive viscous damping `D_if`,
//!      and exact interface energy `0.5 * sum_f A_f [[u]] . K_if [[u]]`).
//!   - Pillar 3: Finite-Strain Green-Lagrange Total-Lagrangian Nonlinear Elasticity
//!     (`F = I + grad_0 u`, `E = 0.5*(F^T F - I)`, SVK with full 21-constant lab Voigt C
//!      and compressible Neo-Hookean with fail-closed `J <= 0` inversion guard, `P = F S`,
//!      exact `SO(3)`-invariant hourglass-free strain energy `Psi`, consistent Newton-Raphson
//!      tangent `K_T = K_M + K_G` with incremental `load_steps`, Total-Lagrangian Velocity-Verlet
//!      and Implicit HHT-alpha elastodynamics, plus `v22` telemetry and fields `14/15/16`).

use fullmag_ir::{
    ElasticKinematicsIR, FdmElastodynamicsPlanIR, FdmMechanicalLayoutIR,
    FiniteStrainConstitutiveModelIR, NonlinearMechanicsSolverConfigIR,
    ResolvedMechanicalInterfacePlanIR,
};

use crate::EngineError;

use super::absorbers_and_drives::{
    AcousticDriveEvaluator, AdeCfsPmlEngine, PerObjectAblDamping, ThermalMechanicalBath,
};
use super::boundary_closure::DynamicGhostTractions;
use super::quasistatic::QuasistaticSolveReport;
use super::staggered_grid::{
    eval_melcher_rotational_o2, eval_shape_rotation_o2, EdgeClosureKind, EdgeFamily,
    MechanicalMagneticSource, StaggeredVirieuxGrid,
};
use super::verlet_multirate::ForceEvalScratch;
use super::{MechanicalEnergySummary, ReconstructedCellMechanics, StaggeredMechanicalState};

/// Symmetric upper-triangle 6-element `[xx, xy, xz, yy, yz, zz]` -> 3x3 matrix.
#[inline]
pub fn upper6_to_mat3(u: &[f64; 6]) -> [[f64; 3]; 3] {
    [
        [u[0], u[1], u[2]],
        [u[1], u[3], u[4]],
        [u[2], u[4], u[5]],
    ]
}

/// Resolved Schoenberg interface material parameters in lab coordinates.
#[derive(Debug, Clone)]
pub struct SchoenbergInterfaceData {
    pub id: String,
    pub material_id_a: u16,
    pub material_id_b: u16,
    /// Axis normal to interface (`Some(0|1|2)` or `None` for any axis).
    pub axis: Option<u8>,
    pub normal_lab: [f64; 3],
    pub tangent1_lab: [f64; 3],
    pub tangent2_lab: [f64; 3],
    pub k_principal: [f64; 3],
    pub d_principal: [f64; 3],
    pub k_lab: [[f64; 3]; 3],
    pub d_lab: [[f64; 3]; 3],
    pub has_offdiag_k: bool,
    pub has_damping: bool,
}

impl SchoenbergInterfaceData {
    pub fn from_plan(row: &ResolvedMechanicalInterfacePlanIR) -> Self {
        let k_lab = upper6_to_mat3(&row.k_lab_upper6_pa_per_m);
        let d_lab = upper6_to_mat3(&row.d_lab_upper6_pa_s_per_m);
        let k_scale = k_lab[0][0]
            .abs()
            .max(k_lab[1][1].abs())
            .max(k_lab[2][2].abs())
            .max(1.0);
        let has_offdiag_k = k_lab[0][1].abs() > 1.0e-13 * k_scale
            || k_lab[0][2].abs() > 1.0e-13 * k_scale
            || k_lab[1][2].abs() > 1.0e-13 * k_scale;
        let has_damping = row.d_principal_pa_s_per_m.iter().any(|&v| v > 0.0)
            || row.d_lab_upper6_pa_s_per_m.iter().any(|&v| v.abs() > 0.0);
        Self {
            id: row.id.clone(),
            material_id_a: row.material_id_a,
            material_id_b: row.material_id_b,
            axis: row.fdm_axis,
            normal_lab: row.normal_lab,
            tangent1_lab: row.tangent1_lab,
            tangent2_lab: row.tangent2_lab,
            k_principal: row.k_principal_pa_per_m,
            d_principal: row.d_principal_pa_s_per_m,
            k_lab,
            d_lab,
            has_offdiag_k,
            has_damping,
        }
    }

    #[inline]
    pub fn matches_pair(&self, axis: usize, m0: u16, m1: u16) -> bool {
        if let Some(ax) = self.axis {
            if usize::from(ax) != axis {
                return false;
            }
        }
        (m0 == self.material_id_a && m1 == self.material_id_b)
            || (m0 == self.material_id_b && m1 == self.material_id_a)
    }
}

/// Split interior normal face along a Schoenberg interface plane (`u_alpha^-` lives at `(axis, face_idx)`,
/// `u_alpha^+` lives at `u_split_plus[split_idx]`).
#[derive(Debug, Clone, Copy)]
pub struct SchoenbergFaceSplit {
    pub axis: usize,
    pub face_idx: usize,
    pub c_minus: usize,
    pub c_plus: usize,
    pub iface_idx: usize,
    pub area: f64,
    pub h_axis: f64,
    pub mass_minus: f64,
    pub mass_plus: f64,
    pub cv_half: f64,
    pub rayleigh_minus: f64,
    pub rayleigh_plus: f64,
    pub thermal_minus: f64,
    pub thermal_plus: f64,
    pub body_force_half: f64,
    pub k_nn: f64,
    pub d_nn: f64,
    /// Two tangential axes `(t1, t2)` != `axis` and incident slip edge indices (up to 2 per axis).
    pub tan_axes: [usize; 2],
    pub tan_slip_edges: [[usize; 2]; 2],
    pub tan_slip_counts: [u8; 2],
}

/// Shear edge lying on a Schoenberg interface plane, carrying exact series-spring compliance
/// and optional tangential slip jump `w_slip`.
#[derive(Debug, Clone, Copy)]
pub struct SchoenbergEdgeSlip {
    pub family: usize,
    pub edge_idx: usize,
    pub iface_idx: usize,
    pub normal_axis: usize,
    pub slip_axis: usize,
    /// True when `normal_axis == q` (`g1 = d_q u_p` crosses interface), false when `normal_axis == p`.
    pub normal_is_q: bool,
    pub area_e: f64,
    pub h_axis: f64,
    pub c_harm: f64,
    pub eta_harm: f64,
    pub k_slip: f64,
    pub d_slip: f64,
    pub c_eff_series: f64,
    /// Split face indices for the two normal faces forming the in-plane gradient along `slip_axis`.
    pub norm_split_m: usize,
    pub norm_split_p: usize,
    /// Up to 2 interface faces sharing this edge (for off-diagonal lab `K_if` coupling).
    pub adj_splits: [usize; 2],
    pub adj_split_count: u8,
}

impl SchoenbergEdgeSlip {
    fn has_viscous_memory(&self) -> bool {
        self.d_slip > 0.0 || self.eta_harm > 0.0
    }
}

/// Precomputed v2.2 topology & parameters stored on `StaggeredVirieuxGrid`.
#[derive(Debug, Clone, Default)]
pub struct V22GridExtension {
    pub has_v22: bool,
    pub has_schoenberg: bool,
    pub has_green_lagrange: bool,
    pub has_offdiag_interface: bool,
    pub has_interface_damping: bool,
    pub kinematics: ElasticKinematicsIR,
    pub nonlinear_solver: NonlinearMechanicsSolverConfigIR,
    pub mat_kinematics: Vec<ElasticKinematicsIR>,
    pub mat_constitutive: Vec<FiniteStrainConstitutiveModelIR>,
    pub interfaces: Vec<SchoenbergInterfaceData>,
    pub split_faces: Vec<SchoenbergFaceSplit>,
    /// Maps `(axis, face_idx)` -> index in `split_faces` (`usize::MAX` if not split).
    pub face_to_split: [Vec<usize>; 3],
    pub slip_edges: Vec<SchoenbergEdgeSlip>,
    /// Maps `(family, edge_idx)` -> index in `slip_edges` (`usize::MAX` if not on interface).
    pub edge_to_slip: [Vec<usize>; 3],
}

/// Mutable v2.2 state stored on `StaggeredMechanicalState`.
#[derive(Debug, Clone, Default)]
pub struct V22MechanicalState {
    pub u_split_plus: Vec<f64>,
    pub v_split_plus: Vec<f64>,
    pub f_split_plus_cache: Vec<f64>,
    pub hht_a_split_plus: Vec<f64>,
    /// Tangential slip jumps `w_slip` [m] on `slip_edges`.
    pub edge_slip_w: Vec<f64>,
    pub edge_slip_w_dot: Vec<f64>,
    /// Nonlinear Green-Lagrange ghost variables (`g1` for `GhostQ`, `g2` for `GhostP`, `s` for `CornerBothFree`).
    pub gl_ghost_g: Vec<f64>,
    pub gl_ghost_g_dot: Vec<f64>,
    /// Telemetry matching `fullmag_fdm_elastodynamics_v22_telemetry_v1`.
    pub last_newton_iterations: u32,
    pub total_newton_iterations: u32,
    pub last_newton_rel_residual: f64,
    pub last_interface_energy_j: f64,
    pub min_deformation_jacobian: f64,
    pub max_green_lagrange_strain: f64,
}

impl V22MechanicalState {
    pub fn zeros(ext: &V22GridExtension, n_ghost: usize) -> Self {
        let ns = ext.split_faces.len();
        let ne = ext.slip_edges.len();
        Self {
            u_split_plus: vec![0.0; ns],
            v_split_plus: vec![0.0; ns],
            f_split_plus_cache: vec![0.0; ns],
            hht_a_split_plus: vec![0.0; ns],
            edge_slip_w: vec![0.0; ne],
            edge_slip_w_dot: vec![0.0; ne],
            gl_ghost_g: vec![0.0; n_ghost],
            gl_ghost_g_dot: vec![0.0; n_ghost],
            last_newton_iterations: 0,
            total_newton_iterations: 0,
            last_newton_rel_residual: 0.0,
            last_interface_energy_j: 0.0,
            min_deformation_jacobian: 1.0,
            max_green_lagrange_strain: 0.0,
        }
    }

    pub fn ensure_sizes(&mut self, ext: &V22GridExtension, n_ghost: usize) {
        let ns = ext.split_faces.len();
        let ne = ext.slip_edges.len();
        if self.u_split_plus.len() != ns {
            self.u_split_plus.resize(ns, 0.0);
            self.v_split_plus.resize(ns, 0.0);
            self.f_split_plus_cache.resize(ns, 0.0);
            self.hht_a_split_plus.resize(ns, 0.0);
        }
        if self.edge_slip_w.len() != ne {
            self.edge_slip_w.resize(ne, 0.0);
            self.edge_slip_w_dot.resize(ne, 0.0);
        }
        if self.gl_ghost_g.len() != n_ghost {
            self.gl_ghost_g.resize(n_ghost, 0.0);
            self.gl_ghost_g_dot.resize(n_ghost, 0.0);
        }
    }
}

/// Public v2.2 telemetry summary matching `fullmag_fdm_elastodynamics_v22_telemetry_v1`.
#[derive(Debug, Clone, Copy, Default)]
pub struct FdmV22Telemetry {
    pub green_lagrange_active: bool,
    pub schoenberg_interface_count: u32,
    pub last_newton_iterations: u32,
    pub total_newton_iterations: u32,
    pub last_newton_rel_residual: f64,
    pub interface_energy_j: f64,
    pub min_deformation_jacobian: f64,
    pub max_green_lagrange_strain: f64,
}

/// Build `V22GridExtension` from `FdmElastodynamicsPlanIR` and update face/edge metadata
/// on `grid` when Schoenberg interfaces are present.
pub fn build_v22_extension(
    plan: &FdmElastodynamicsPlanIR,
    grid: &mut StaggeredVirieuxGrid,
) -> Result<(), EngineError> {
    let mat_kinematics: Vec<ElasticKinematicsIR> = plan
        .materials_voigt_lab
        .iter()
        .map(|m| m.kinematics)
        .collect();
    let mat_constitutive: Vec<FiniteStrainConstitutiveModelIR> = plan
        .materials_voigt_lab
        .iter()
        .map(|m| m.constitutive_model)
        .collect();
    let has_green_lagrange = plan.kinematics == ElasticKinematicsIR::GreenLagrange
        || mat_kinematics
            .iter()
            .any(|&k| k == ElasticKinematicsIR::GreenLagrange);
    let interfaces: Vec<SchoenbergInterfaceData> = plan
        .mechanical_interfaces
        .iter()
        .map(SchoenbergInterfaceData::from_plan)
        .collect();
    let has_schoenberg = !interfaces.is_empty();
    let has_v22 = has_green_lagrange || has_schoenberg;
    let nonlinear_solver = plan.nonlinear_solver.clone().unwrap_or_default();

    let mut ext = V22GridExtension {
        has_v22,
        has_schoenberg,
        has_green_lagrange,
        has_offdiag_interface: interfaces.iter().any(|i| i.has_offdiag_k),
        has_interface_damping: interfaces.iter().any(|i| i.has_damping),
        kinematics: if has_green_lagrange {
            ElasticKinematicsIR::GreenLagrange
        } else {
            ElasticKinematicsIR::SmallStrain
        },
        nonlinear_solver,
        mat_kinematics,
        mat_constitutive,
        interfaces,
        split_faces: Vec::new(),
        face_to_split: [
            vec![usize::MAX; grid.n_fx],
            vec![usize::MAX; grid.n_fy],
            vec![usize::MAX; grid.n_fz],
        ],
        slip_edges: Vec::new(),
        edge_to_slip: [
            vec![usize::MAX; grid.edges[0].len()],
            vec![usize::MAX; grid.edges[1].len()],
            vec![usize::MAX; grid.edges[2].len()],
        ],
    };

    if has_schoenberg {
        let mut total_matched_faces = 0usize;
        for axis in 0..3 {
            if grid.layout == FdmMechanicalLayoutIR::PlaneStress2D && axis == 2 {
                continue;
            }
            let area = grid.vc / grid.cell_m[axis];
            let h_axis = grid.cell_m[axis];
            let faces_len = match axis {
                0 => grid.faces_x.len(),
                1 => grid.faces_y.len(),
                2 => grid.faces_z.len(),
                _ => unreachable!(),
            };
            for fi in 0..faces_len {
                let f = match axis {
                    0 => grid.faces_x[fi],
                    1 => grid.faces_y[fi],
                    2 => grid.faces_z[fi],
                    _ => unreachable!(),
                };
                if !f.active || f.is_dirichlet || f.c_minus == usize::MAX || f.c_plus == usize::MAX
                {
                    continue;
                }
                let m0 = grid.material_id_mask[f.c_minus];
                let m1 = grid.material_id_mask[f.c_plus];
                if m0 == 0 || m1 == 0 || m0 == m1 {
                    continue;
                }
                let matched_if = ext
                    .interfaces
                    .iter()
                    .position(|iface| iface.matches_pair(axis, m0, m1));
                let Some(iface_idx) = matched_if else {
                    continue;
                };
                let iface = &ext.interfaces[iface_idx];
                let mat_m = &grid.materials[(m0 - 1) as usize];
                let mat_p = &grid.materials[(m1 - 1) as usize];
                let split_idx = ext.split_faces.len();
                ext.face_to_split[axis][fi] = split_idx;
                let half_cv = 0.5 * grid.vc;
                let half_body = 0.5 * f.static_body_force;
                let mass_m = half_cv * mat_m.density;
                let mass_p = half_cv * mat_p.density;
                let ray_m = mat_m.rayleigh_mass_damping;
                let ray_p = mat_p.rayleigh_mass_damping;
                let th_m = if mat_m.thermal_bath_enabled { ray_m } else { 0.0 };
                let th_p = if mat_p.thermal_bath_enabled { ray_p } else { 0.0 };

                // Convert existing face slot into exact minus-side half-face.
                let f_mut = match axis {
                    0 => &mut grid.faces_x[fi],
                    1 => &mut grid.faces_y[fi],
                    2 => &mut grid.faces_z[fi],
                    _ => unreachable!(),
                };
                f_mut.mass = mass_m;
                f_mut.control_volume = half_cv;
                f_mut.rayleigh_damping = ray_m;
                f_mut.thermal_mass_damping = th_m;
                f_mut.static_body_force = half_body;

                let tan_axes = match axis {
                    0 => [1, 2],
                    1 => [0, 2],
                    2 => [0, 1],
                    _ => unreachable!(),
                };
                ext.split_faces.push(SchoenbergFaceSplit {
                    axis,
                    face_idx: fi,
                    c_minus: f.c_minus,
                    c_plus: f.c_plus,
                    iface_idx,
                    area,
                    h_axis,
                    mass_minus: mass_m,
                    mass_plus: mass_p,
                    cv_half: half_cv,
                    rayleigh_minus: ray_m,
                    rayleigh_plus: ray_p,
                    thermal_minus: th_m,
                    thermal_plus: th_p,
                    body_force_half: half_body,
                    k_nn: iface.k_lab[axis][axis],
                    d_nn: iface.d_lab[axis][axis],
                    tan_axes,
                    tan_slip_edges: [[usize::MAX; 2]; 2],
                    tan_slip_counts: [0; 2],
                });
                total_matched_faces += 1;
            }
        }
        if total_matched_faces == 0 {
            return Err(EngineError::new(
                "schoenberg_interface_no_contact_faces: no active interior cell faces matched Schoenberg interface",
            ));
        }

        // Detect all shear edges lying on Schoenberg interface planes.
        for fam_i in 0..3 {
            let fam = match fam_i {
                0 => EdgeFamily::Yz,
                1 => EdgeFamily::Xz,
                2 => EdgeFamily::Xy,
                _ => unreachable!(),
            };
            let (p, q) = fam.axes();
            let ne = grid.edges[fam_i].len();
            for ei in 0..ne {
                let e = grid.edges[fam_i][ei];
                if e.kind == EdgeClosureKind::Air || e.n_mech < 2 {
                    continue;
                }
                // Check if interface normal is `q` (so `fq_minus`/`fq_plus` are split along `q`)
                // or `p` (so `fp_minus`/`fp_plus` are split along `p`).
                let split_q_m = if e.fq_minus != usize::MAX {
                    ext.face_to_split[q][e.fq_minus]
                } else {
                    usize::MAX
                };
                let split_q_p = if e.fq_plus != usize::MAX {
                    ext.face_to_split[q][e.fq_plus]
                } else {
                    usize::MAX
                };
                let split_p_m = if e.fp_minus != usize::MAX {
                    ext.face_to_split[p][e.fp_minus]
                } else {
                    usize::MAX
                };
                let split_p_p = if e.fp_plus != usize::MAX {
                    ext.face_to_split[p][e.fp_plus]
                } else {
                    usize::MAX
                };

                let q_hits = usize::from(split_q_m != usize::MAX) + usize::from(split_q_p != usize::MAX);
                let p_hits = usize::from(split_p_m != usize::MAX) + usize::from(split_p_p != usize::MAX);
                if q_hits == 0 && p_hits == 0 {
                    continue;
                }
                let (normal_is_q, normal_axis, slip_axis, norm_split_m, norm_split_p) =
                    if q_hits >= p_hits {
                        (true, q, p, split_q_m, split_q_p)
                    } else {
                        (false, p, q, split_p_m, split_p_p)
                    };
                let ref_split = if norm_split_m != usize::MAX {
                    norm_split_m
                } else {
                    norm_split_p
                };
                let iface_idx = ext.split_faces[ref_split].iface_idx;
                let iface = &ext.interfaces[iface_idx];
                let h_axis = grid.cell_m[normal_axis];
                let area_e = e.volume / h_axis;
                let c_harm = e.c_eff;
                let eta_harm = e.eta_eff;
                let k_slip = iface.k_lab[slip_axis][slip_axis];
                let d_slip = iface.d_lab[slip_axis][slip_axis];
                let c_eff_series = if c_harm > 0.0 && k_slip > 0.0 {
                    (c_harm * h_axis * k_slip) / (c_harm + h_axis * k_slip)
                } else {
                    0.0
                };

                let mut adj_splits = [usize::MAX; 2];
                let mut adj_split_count = 0u8;
                for &sp in &[norm_split_m, norm_split_p] {
                    if sp != usize::MAX {
                        adj_splits[adj_split_count as usize] = sp;
                        adj_split_count += 1;
                    }
                }
                let se_idx = ext.slip_edges.len();
                ext.edge_to_slip[fam_i][ei] = se_idx;
                ext.slip_edges.push(SchoenbergEdgeSlip {
                    family: fam_i,
                    edge_idx: ei,
                    iface_idx,
                    normal_axis,
                    slip_axis,
                    normal_is_q,
                    area_e,
                    h_axis,
                    c_harm,
                    eta_harm,
                    k_slip,
                    d_slip,
                    c_eff_series,
                    norm_split_m,
                    norm_split_p,
                    adj_splits,
                    adj_split_count,
                });

                // Register back-links on adjacent split faces for off-diagonal interface coupling.
                for k in 0..(adj_split_count as usize) {
                    let sp = adj_splits[k];
                    let sf = &mut ext.split_faces[sp];
                    let slot = if sf.tan_axes[0] == slip_axis { 0 } else { 1 };
                    let cnt = sf.tan_slip_counts[slot] as usize;
                    if cnt < 2 {
                        sf.tan_slip_edges[slot][cnt] = se_idx;
                        sf.tan_slip_counts[slot] += 1;
                    }
                }
            }
        }
    }

    grid.v22 = ext;
    Ok(())
}

/// Include exact Schoenberg split-normal spring/dashpot stability limit in explicit CFL `dt`.
pub fn refine_cfl_for_schoenberg(grid: &StaggeredVirieuxGrid, dt_bulk: f64, cfl_safety: f64) -> f64 {
    if !grid.v22.has_schoenberg {
        return dt_bulk;
    }
    let mut dt_min = dt_bulk;
    for sf in &grid.v22.split_faces {
        if sf.mass_minus <= 0.0 || sf.mass_plus <= 0.0 || sf.k_nn <= 0.0 {
            continue;
        }
        let inv_m_red = (1.0 / sf.mass_minus) + (1.0 / sf.mass_plus);
        let c_m = grid
            .cell_material(sf.c_minus)
            .map_or(0.0, |m| m.c_lab[sf.axis][sf.axis]);
        let c_p = grid
            .cell_material(sf.c_plus)
            .map_or(0.0, |m| m.c_lab[sf.axis][sf.axis]);
        let k_bulk = sf.area * (c_m.max(c_p)) / sf.h_axis;
        let omega_max = (sf.area * sf.k_nn * inv_m_red + 2.0 * k_bulk / sf.mass_minus.min(sf.mass_plus))
            .max(1.0e-30)
            .sqrt();
        let dt_if = cfl_safety.clamp(0.05, 0.99) * (2.0 / omega_max);
        dt_min = dt_min.min(dt_if);
    }
    dt_min
}

// ============================================================================
// Low-level 3x3 & Hyperelastic Constitutive Primitives (Strict FP64)
// ============================================================================

#[inline]
pub fn det_3x3(m: &[[f64; 3]; 3]) -> f64 {
    m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
        - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
        + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0])
}

#[inline]
fn inv_sym_3x3(c: &[[f64; 3]; 3]) -> Result<[[f64; 3]; 3], EngineError> {
    let c00 = c[1][1] * c[2][2] - c[1][2] * c[2][1];
    let c01 = -(c[1][0] * c[2][2] - c[1][2] * c[2][0]);
    let c02 = c[1][0] * c[2][1] - c[1][1] * c[2][0];
    let det = c[0][0] * c00 + c[0][1] * c01 + c[0][2] * c02;
    if !det.is_finite() || det <= 1.0e-300 {
        return Err(EngineError::new(
            "green_lagrange_inverted_element: singular right Cauchy-Green tensor C",
        ));
    }
    let inv = 1.0 / det;
    let c11 = c[0][0] * c[2][2] - c[0][2] * c[2][0];
    let c12 = -(c[0][0] * c[2][1] - c[0][1] * c[2][0]);
    let c22 = c[0][0] * c[1][1] - c[0][1] * c[1][0];
    Ok([
        [c00 * inv, c01 * inv, c02 * inv],
        [c01 * inv, c11 * inv, c12 * inv],
        [c02 * inv, c12 * inv, c22 * inv],
    ])
}

#[inline]
fn voigt6_to_sym3(s: &[f64; 6]) -> [[f64; 3]; 3] {
    [
        [s[0], s[5], s[4]],
        [s[5], s[1], s[3]],
        [s[4], s[3], s[2]],
    ]
}

#[inline]
fn mul_3x3(a: &[[f64; 3]; 3], b: &[[f64; 3]; 3]) -> [[f64; 3]; 3] {
    let mut out = [[0.0_f64; 3]; 3];
    for i in 0..3 {
        for j in 0..3 {
            out[i][j] = a[i][0] * b[0][j] + a[i][1] * b[1][j] + a[i][2] * b[2][j];
        }
    }
    out
}

/// Voigt index mapping: `0->(0,0), 1->(1,1), 2->(2,2), 3->(1,2), 4->(0,2), 5->(0,1)`.
const VOIGT_PAIR: [(usize, usize); 6] = [(0, 0), (1, 1), (2, 2), (1, 2), (0, 2), (0, 1)];

/// Evaluate exact hyperelastic constitutive state for one cell:
/// returns `(J, E_voigt_eng, S_voigt, psi_el, D_mat_6x6)` or fails closed on `J <= 0`.
#[inline]
pub fn eval_hyperelastic_cell(
    f_mat: &[[f64; 3]; 3],
    c_lab: &[[f64; 6]; 6],
    kinematics: ElasticKinematicsIR,
    constitutive: FiniteStrainConstitutiveModelIR,
) -> Result<(f64, [f64; 6], [f64; 6], f64, [[f64; 6]; 6]), EngineError> {
    let j_det = det_3x3(f_mat);
    if !j_det.is_finite() || j_det <= 0.0 {
        return Err(EngineError::new(format!(
            "green_lagrange_inverted_element: non-positive deformation Jacobian J={j_det:.6e} <= 0"
        )));
    }
    if kinematics == ElasticKinematicsIR::SmallStrain {
        let h00 = f_mat[0][0] - 1.0;
        let h11 = f_mat[1][1] - 1.0;
        let h22 = f_mat[2][2] - 1.0;
        let e_v = [
            h00,
            h11,
            h22,
            f_mat[1][2] + f_mat[2][1],
            f_mat[0][2] + f_mat[2][0],
            f_mat[0][1] + f_mat[1][0],
        ];
        let mut s_v = [0.0_f64; 6];
        let mut psi = 0.0_f64;
        for i in 0..6 {
            let mut sum = 0.0;
            for j in 0..6 {
                sum += c_lab[i][j] * e_v[j];
            }
            s_v[i] = sum;
            psi += 0.5 * e_v[i] * sum;
        }
        return Ok((j_det, e_v, s_v, psi, *c_lab));
    }

    // C = F^T F
    let mut c_rcg = [[0.0_f64; 3]; 3];
    for i in 0..3 {
        for j in 0..3 {
            c_rcg[i][j] =
                f_mat[0][i] * f_mat[0][j] + f_mat[1][i] * f_mat[1][j] + f_mat[2][i] * f_mat[2][j];
        }
    }
    // Engineering Voigt Green-Lagrange strain E = 0.5*(C - I): [E00, E11, E22, 2E12, 2E02, 2E01]
    let e_v = [
        0.5 * (c_rcg[0][0] - 1.0),
        0.5 * (c_rcg[1][1] - 1.0),
        0.5 * (c_rcg[2][2] - 1.0),
        c_rcg[1][2],
        c_rcg[0][2],
        c_rcg[0][1],
    ];

    match constitutive {
        FiniteStrainConstitutiveModelIR::SaintVenantKirchhoff => {
            let mut s_v = [0.0_f64; 6];
            let mut psi = 0.0_f64;
            for i in 0..6 {
                let mut sum = 0.0;
                for j in 0..6 {
                    sum += c_lab[i][j] * e_v[j];
                }
                s_v[i] = sum;
                psi += 0.5 * e_v[i] * sum;
            }
            Ok((j_det, e_v, s_v, psi, *c_lab))
        }
        FiniteStrainConstitutiveModelIR::NeoHookean => {
            let mu = c_lab[3][3];
            let lam = c_lab[0][1];
            let c_inv = inv_sym_3x3(&c_rcg)?;
            let ln_j = j_det.ln();
            let tr_c = c_rcg[0][0] + c_rcg[1][1] + c_rcg[2][2];
            let psi = 0.5 * mu * (tr_c - 3.0 - 2.0 * ln_j) + 0.5 * lam * ln_j * ln_j;
            let coeff_cinv = lam * ln_j - mu;
            let s_v = [
                mu + coeff_cinv * c_inv[0][0],
                mu + coeff_cinv * c_inv[1][1],
                mu + coeff_cinv * c_inv[2][2],
                coeff_cinv * c_inv[1][2],
                coeff_cinv * c_inv[0][2],
                coeff_cinv * c_inv[0][1],
            ];
            let mu_eff = mu - lam * ln_j;
            let mut d_mat = [[0.0_f64; 6]; 6];
            for ii in 0..6 {
                let (i, j) = VOIGT_PAIR[ii];
                for jj in ii..6 {
                    let (k, l) = VOIGT_PAIR[jj];
                    let val = lam * c_inv[i][j] * c_inv[k][l]
                        + mu_eff * (c_inv[i][k] * c_inv[j][l] + c_inv[i][l] * c_inv[j][k]);
                    d_mat[ii][jj] = val;
                    d_mat[jj][ii] = val;
                }
            }
            Ok((j_det, e_v, s_v, psi, d_mat))
        }
    }
}

// ============================================================================
// Split-Face Staggered Read / Edge Kinematics Helpers
// ============================================================================

/// Read cell `c`'s `(lo, hi)` normal face displacements along `axis`, accounting for
/// Schoenberg split normal faces (`c_plus` reads `u_split_plus[sp]`, `c_minus` reads `u_axis[face]`).
#[inline]
pub fn read_cell_normal_pair(
    grid: &StaggeredVirieuxGrid,
    axis: usize,
    ix: usize,
    iy: usize,
    iz: usize,
    u_axis: &[f64],
    u_split_plus: &[f64],
) -> (f64, f64) {
    let (f0, f1) = grid.cell_normal_faces(axis, ix, iy, iz);
    let u0 = if grid.v22.has_schoenberg {
        let sp = grid.v22.face_to_split[axis][f0];
        if sp != usize::MAX {
            u_split_plus[sp]
        } else {
            u_axis[f0]
        }
    } else {
        u_axis[f0]
    };
    let u1 = u_axis[f1];
    (u0, u1)
}

/// Compute edge gradients `(g1, g2)` for all 3 edge families, honoring:
/// - load scale `dirichlet_scale` (`0.0` for homogeneous tangent/velocity, `lambda_s` for load step),
/// - Schoenberg split normal faces (averaging `u^-` and `u^+` along the interface plane),
/// - Schoenberg tangential slip jumps `w_slip` (`subtract_slip = true` subtracts `w / h` from the
///   interface-crossing gradient),
/// - Green-Lagrange ghost variables `gl_ghost_g`.
#[allow(clippy::too_many_arguments)]
fn compute_v22_edge_gradients(
    grid: &StaggeredVirieuxGrid,
    ux: &[f64],
    uy: &[f64],
    uz: &[f64],
    u_split_plus: &[f64],
    edge_slip_w: &[f64],
    ghost_var: &[f64],
    dirichlet_scale: f64,
    use_gl_ghost_param: bool,
    subtract_slip: bool,
    out_g1: &mut [Vec<f64>; 3],
    out_g2: &mut [Vec<f64>; 3],
) {
    let u_comp = |axis: usize| -> &[f64] {
        match axis {
            0 => ux,
            1 => uy,
            2 => uz,
            _ => unreachable!(),
        }
    };
    for fam_i in 0..3 {
        let edges = &grid.edges[fam_i];
        out_g1[fam_i].resize(edges.len(), 0.0);
        out_g2[fam_i].resize(edges.len(), 0.0);
        for (ei, e) in edges.iter().enumerate() {
            if e.kind == EdgeClosureKind::Air {
                out_g1[fam_i][ei] = 0.0;
                out_g2[fam_i][ei] = 0.0;
                continue;
            }
            let (p, q) = e.family.axes();
            let up = u_comp(p);
            let uq = u_comp(q);
            let inv_dq = 1.0 / grid.cell_m[q];
            let inv_dp = 1.0 / grid.cell_m[p];
            let ud_p = dirichlet_scale * e.u_dirichlet_p;
            let ud_q = dirichlet_scale * e.u_dirichlet_q;

            let se_idx = if grid.v22.has_schoenberg {
                grid.v22.edge_to_slip[fam_i][ei]
            } else {
                usize::MAX
            };
            let read_face_avg = |axis: usize, f: usize, arr: &[f64], is_split_dir: bool| -> f64 {
                if is_split_dir && grid.v22.has_schoenberg {
                    let sp = grid.v22.face_to_split[axis][f];
                    if sp != usize::MAX {
                        return 0.5 * (arr[f] + u_split_plus[sp]);
                    }
                }
                arr[f]
            };
            let split_along_q = se_idx != usize::MAX && grid.v22.slip_edges[se_idx].normal_is_q;
            let split_along_p = se_idx != usize::MAX && !grid.v22.slip_edges[se_idx].normal_is_q;

            let mut g1 = match e.kind {
                EdgeClosureKind::Interior | EdgeClosureKind::DirichletP | EdgeClosureKind::GhostP => {
                    if e.fp_minus != usize::MAX && e.fp_plus != usize::MAX {
                        let um = read_face_avg(p, e.fp_minus, up, split_along_p);
                        let up_v = read_face_avg(p, e.fp_plus, up, split_along_p);
                        (up_v - um) * inv_dq
                    } else if e.fp_minus != usize::MAX {
                        let um = read_face_avg(p, e.fp_minus, up, split_along_p);
                        2.0 * (ud_p - um) * inv_dq
                    } else if e.fp_plus != usize::MAX {
                        let up_v = read_face_avg(p, e.fp_plus, up, split_along_p);
                        2.0 * (up_v - ud_p) * inv_dq
                    } else {
                        0.0
                    }
                }
                EdgeClosureKind::DirichletQ | EdgeClosureKind::CornerBothDirichlet => {
                    if e.fp_minus != usize::MAX {
                        let um = read_face_avg(p, e.fp_minus, up, split_along_p);
                        2.0 * (ud_p - um) * inv_dq
                    } else if e.fp_plus != usize::MAX {
                        let up_v = read_face_avg(p, e.fp_plus, up, split_along_p);
                        2.0 * (up_v - ud_p) * inv_dq
                    } else {
                        0.0
                    }
                }
                EdgeClosureKind::GhostQ | EdgeClosureKind::CornerBothFree | EdgeClosureKind::Air => 0.0,
            };

            let mut g2 = match e.kind {
                EdgeClosureKind::Interior | EdgeClosureKind::DirichletQ | EdgeClosureKind::GhostQ => {
                    if e.fq_minus != usize::MAX && e.fq_plus != usize::MAX {
                        let um = read_face_avg(q, e.fq_minus, uq, split_along_q);
                        let up_v = read_face_avg(q, e.fq_plus, uq, split_along_q);
                        (up_v - um) * inv_dp
                    } else if e.fq_minus != usize::MAX {
                        let um = read_face_avg(q, e.fq_minus, uq, split_along_q);
                        2.0 * (ud_q - um) * inv_dp
                    } else if e.fq_plus != usize::MAX {
                        let up_v = read_face_avg(q, e.fq_plus, uq, split_along_q);
                        2.0 * (up_v - ud_q) * inv_dp
                    } else {
                        0.0
                    }
                }
                EdgeClosureKind::DirichletP | EdgeClosureKind::CornerBothDirichlet => {
                    if e.fq_minus != usize::MAX {
                        let um = read_face_avg(q, e.fq_minus, uq, split_along_q);
                        2.0 * (ud_q - um) * inv_dp
                    } else if e.fq_plus != usize::MAX {
                        let up_v = read_face_avg(q, e.fq_plus, uq, split_along_q);
                        2.0 * (up_v - ud_q) * inv_dp
                    } else {
                        0.0
                    }
                }
                EdgeClosureKind::GhostP | EdgeClosureKind::CornerBothFree | EdgeClosureKind::Air => 0.0,
            };

            match e.kind {
                EdgeClosureKind::GhostQ => {
                    let gv = ghost_var[e.ghost_idx];
                    g1 = if use_gl_ghost_param { gv } else { 2.0 * gv - g2 };
                }
                EdgeClosureKind::GhostP => {
                    let gv = ghost_var[e.ghost_idx];
                    g2 = if use_gl_ghost_param { gv } else { 2.0 * gv - g1 };
                }
                EdgeClosureKind::CornerBothFree => {
                    // Filled in pass 2 using opp_edge_idx.
                    let gv = ghost_var[e.ghost_idx];
                    g1 = gv;
                    g2 = gv;
                }
                _ => {}
            }

            if subtract_slip && se_idx != usize::MAX {
                let se = &grid.v22.slip_edges[se_idx];
                let slip_strain = edge_slip_w[se_idx] / se.h_axis;
                if se.normal_is_q {
                    g1 -= slip_strain;
                } else {
                    g2 -= slip_strain;
                }
            }

            out_g1[fam_i][ei] = g1;
            out_g2[fam_i][ei] = g2;
        }
        // Pass 2: CornerBothFree copies antisymmetric rotation `omega_opp = 0.5*(g1_opp - g2_opp)`.
        for (ei, e) in edges.iter().enumerate() {
            if e.kind == EdgeClosureKind::CornerBothFree && e.opp_edge_idx != usize::MAX {
                let opp = e.opp_edge_idx;
                let omega_opp = 0.5 * (out_g1[fam_i][opp] - out_g2[fam_i][opp]);
                let s = ghost_var[e.ghost_idx];
                out_g1[fam_i][ei] = s + omega_opp;
                out_g2[fam_i][ei] = s - omega_opp;
            }
        }
    }
}

/// Evaluate total hyperelastic + Schoenberg internal forces `F_int = -dPsi/du + F_ext`,
/// ghost residuals `R_g = dPsi/dg - R_g_ext`, tangential slip residuals `R_w = dPsi/dw`,
/// plus exact energies and cell kinematic diagnostics.
#[derive(Debug, Clone, Default)]
pub struct V22EvalResult {
    pub e_el_bulk: f64,
    pub e_if: f64,
    pub e_mel: f64,
    pub min_jacobian: f64,
    pub max_gl_strain: f64,
}

#[derive(Debug, Clone, Default)]
pub struct V22CellStateCache {
    pub f_mat: Vec<[[f64; 3]; 3]>,
    pub s_tot_mat: Vec<[[f64; 3]; 3]>,
    pub d_mat: Vec<[[f64; 6]; 6]>,
    pub e_voigt: Vec<[f64; 6]>,
    pub s_voigt: Vec<[f64; 6]>,
    pub p_mat: Vec<[[f64; 3]; 3]>,
    pub psi_cell: Vec<f64>,
    pub edge_g1: [Vec<f64>; 3],
    pub edge_g2: [Vec<f64>; 3],
    pub edge_g1_dot: [Vec<f64>; 3],
    pub edge_g2_dot: [Vec<f64>; 3],
    pub cell_h: Vec<[[f64; 3]; 3]>,
    pub cell_omega: Vec<[f64; 3]>,
    pub cell_mel_sym: Vec<[f64; 6]>,
    pub cell_mel_rot: Vec<[f64; 3]>,
}

impl V22CellStateCache {
    pub fn ensure(&mut self, grid: &StaggeredVirieuxGrid) {
        let nc = grid.cell_count();
        if self.f_mat.len() != nc {
            self.f_mat.resize(nc, [[0.0; 3]; 3]);
            self.s_tot_mat.resize(nc, [[0.0; 3]; 3]);
            self.d_mat.resize(nc, [[0.0; 6]; 6]);
            self.e_voigt.resize(nc, [0.0; 6]);
            self.s_voigt.resize(nc, [0.0; 6]);
            self.p_mat.resize(nc, [[0.0; 3]; 3]);
            self.psi_cell.resize(nc, 0.0);
            self.cell_h.resize(nc, [[0.0; 3]; 3]);
            self.cell_omega.resize(nc, [0.0; 3]);
            self.cell_mel_sym.resize(nc, [0.0; 6]);
            self.cell_mel_rot.resize(nc, [0.0; 3]);
        }
        for f in 0..3 {
            let ne = grid.edges[f].len();
            if self.edge_g1[f].len() != ne {
                self.edge_g1[f].resize(ne, 0.0);
                self.edge_g2[f].resize(ne, 0.0);
                self.edge_g1_dot[f].resize(ne, 0.0);
                self.edge_g2_dot[f].resize(ne, 0.0);
            }
        }
    }
}

/// Evaluate exact variational Total-Lagrangian forces `F_tot = F_ext - dPsi/du`, ghost residual `R_g = dPsi/dg - R_g_ext`,
/// and Schoenberg tangential slip residual `R_w = dPsi/dw`.
///
/// Supports BOTH `GreenLagrange` AND `SmallStrain + Schoenberg` seamlessly through the unified
/// variational potential!
#[allow(clippy::too_many_arguments)]
pub fn evaluate_v22_forces_and_residuals(
    grid: &StaggeredVirieuxGrid,
    ux: &[f64],
    uy: &[f64],
    uz: &[f64],
    u_split_plus: &[f64],
    edge_slip_w: &[f64],
    ghost_var: &[f64],
    vx_opt: Option<(&[f64], &[f64], &[f64], &[f64], &[f64], &[f64])>,
    mag_src: MechanicalMagneticSource<'_>,
    cell_drive_stress: Option<&[[f64; 6]]>,
    dyn_ghost_tractions: Option<&DynamicGhostTractions>,
    load_scale: f64,
    include_external_loads: bool,
    cache: &mut V22CellStateCache,
    fx_out: &mut [f64],
    fy_out: &mut [f64],
    fz_out: &mut [f64],
    f_split_out: &mut [f64],
    r_ghost_out: &mut [f64],
    r_slip_out: &mut [f64],
) -> Result<V22EvalResult, EngineError> {
    cache.ensure(grid);
    fx_out.fill(0.0);
    fy_out.fill(0.0);
    fz_out.fill(0.0);
    f_split_out.fill(0.0);
    r_ghost_out.fill(0.0);
    r_slip_out.fill(0.0);

    let is_ps2d = grid.layout == FdmMechanicalLayoutIR::PlaneStress2D;
    let use_virieux_edge_split = !grid.v22.has_green_lagrange;
    let inv_dx = 1.0 / grid.cell_m[0];
    let inv_dy = 1.0 / grid.cell_m[1];
    let inv_dz = 1.0 / grid.cell_m[2];

    compute_v22_edge_gradients(
        grid,
        ux,
        uy,
        uz,
        u_split_plus,
        edge_slip_w,
        ghost_var,
        load_scale,
        true,
        true,
        &mut cache.edge_g1,
        &mut cache.edge_g2,
    );

    let has_vel = vx_opt.is_some();
    if let Some((vx, vy, vz, v_sp, w_dot, g_dot)) = vx_opt {
        if grid.has_any_viscosity {
            compute_v22_edge_gradients(
                grid,
                vx,
                vy,
                vz,
                v_sp,
                w_dot,
                g_dot,
                0.0,
                true,
                true,
                &mut cache.edge_g1_dot,
                &mut cache.edge_g2_dot,
            );
        }
    }

    let mut edge_g1_force = [
        vec![0.0_f64; grid.edges[0].len()],
        vec![0.0_f64; grid.edges[1].len()],
        vec![0.0_f64; grid.edges[2].len()],
    ];
    let mut edge_g2_force = [
        vec![0.0_f64; grid.edges[0].len()],
        vec![0.0_f64; grid.edges[1].len()],
        vec![0.0_f64; grid.edges[2].len()],
    ];

    let mut e_el_bulk = 0.0_f64;
    let mut e_mel_total = 0.0_f64;
    let mut min_j = f64::INFINITY;
    let mut max_e = 0.0_f64;

    for iz in 0..grid.nz {
        for iy in 0..grid.ny {
            for ix in 0..grid.nx {
                let c = grid.cell_idx(ix, iy, iz);
                let Some(mat) = grid.cell_material(c) else {
                    cache.psi_cell[c] = 0.0;
                    cache.e_voigt[c] = [0.0; 6];
                    cache.s_voigt[c] = [0.0; 6];
                    cache.p_mat[c] = [[0.0; 3]; 3];
                    continue;
                };
                let mid_idx = (grid.material_id_mask[c] - 1) as usize;
                let mat_kin = grid
                    .v22
                    .mat_kinematics
                    .get(mid_idx)
                    .copied()
                    .unwrap_or(grid.v22.kinematics);
                let mat_con = grid
                    .v22
                    .mat_constitutive
                    .get(mid_idx)
                    .copied()
                    .unwrap_or(FiniteStrainConstitutiveModelIR::SaintVenantKirchhoff);

                let (ux0, ux1) = read_cell_normal_pair(grid, 0, ix, iy, iz, ux, u_split_plus);
                let (uy0, uy1) = read_cell_normal_pair(grid, 1, ix, iy, iz, uy, u_split_plus);
                let (uz0, uz1) = if is_ps2d {
                    (0.0, 0.0)
                } else {
                    read_cell_normal_pair(grid, 2, ix, iy, iz, uz, u_split_plus)
                };
                let h00 = (ux1 - ux0) * inv_dx;
                let h11 = (uy1 - uy0) * inv_dy;
                let h22 = if is_ps2d { 0.0 } else { (uz1 - uz0) * inv_dz };

                let e_yz = grid.cell_four_edges(EdgeFamily::Yz, ix, iy, iz);
                let e_xz = grid.cell_four_edges(EdgeFamily::Xz, ix, iy, iz);
                let e_xy = grid.cell_four_edges(EdgeFamily::Xy, ix, iy, iz);

                let avg4 = |arr: &[f64], ids: [usize; 4]| -> f64 {
                    0.25 * (arr[ids[0]] + arr[ids[1]] + arr[ids[2]] + arr[ids[3]])
                };
                let (h12, h21, h02, h20) = if is_ps2d {
                    (0.0, 0.0, 0.0, 0.0)
                } else {
                    (
                        avg4(&cache.edge_g1[0], e_yz),
                        avg4(&cache.edge_g2[0], e_yz),
                        avg4(&cache.edge_g1[1], e_xz),
                        avg4(&cache.edge_g2[1], e_xz),
                    )
                };
                let h01 = avg4(&cache.edge_g1[2], e_xy);
                let h10 = avg4(&cache.edge_g2[2], e_xy);

                let h_mat = [[h00, h01, h02], [h10, h11, h12], [h20, h21, h22]];
                let f_mat = [
                    [1.0 + h00, h01, h02],
                    [h10, 1.0 + h11, h12],
                    [h20, h21, 1.0 + h22],
                ];
                cache.cell_h[c] = h_mat;
                cache.f_mat[c] = f_mat;
                cache.cell_omega[c] = [0.5 * (h12 - h21), 0.5 * (h02 - h20), 0.5 * (h01 - h10)];

                let (j_det, e_v, s_el_v, psi_cell_el, d_mat) =
                    eval_hyperelastic_cell(&f_mat, &mat.c_lab, mat_kin, mat_con)?;
                min_j = min_j.min(j_det);
                let emax = e_v[0]
                    .abs()
                    .max(e_v[1].abs())
                    .max(e_v[2].abs())
                    .max((0.5 * e_v[3]).abs())
                    .max((0.5 * e_v[4]).abs())
                    .max((0.5 * e_v[5]).abs());
                max_e = max_e.max(emax);

                // Viscous Kelvin-Voigt stress on objective rate E_dot = 0.5*(F_dot^T F + F^T F_dot).
                let mut s_visc = [0.0_f64; 6];
                if has_vel && mat.has_viscosity {
                    if let Some((vx, vy, vz, v_sp, _, _)) = vx_opt {
                        let (vx0, vx1) = read_cell_normal_pair(grid, 0, ix, iy, iz, vx, v_sp);
                        let (vy0, vy1) = read_cell_normal_pair(grid, 1, ix, iy, iz, vy, v_sp);
                        let (vz0, vz1) = if is_ps2d {
                            (0.0, 0.0)
                        } else {
                            read_cell_normal_pair(grid, 2, ix, iy, iz, vz, v_sp)
                        };
                        let fd00 = (vx1 - vx0) * inv_dx;
                        let fd11 = (vy1 - vy0) * inv_dy;
                        let fd22 = if is_ps2d { 0.0 } else { (vz1 - vz0) * inv_dz };
                        let (fd12, fd21, fd02, fd20) = if is_ps2d {
                            (0.0, 0.0, 0.0, 0.0)
                        } else {
                            (
                                avg4(&cache.edge_g1_dot[0], e_yz),
                                avg4(&cache.edge_g2_dot[0], e_yz),
                                avg4(&cache.edge_g1_dot[1], e_xz),
                                avg4(&cache.edge_g2_dot[1], e_xz),
                            )
                        };
                        let fd01 = avg4(&cache.edge_g1_dot[2], e_xy);
                        let fd10 = avg4(&cache.edge_g2_dot[2], e_xy);
                        let fdot = [[fd00, fd01, fd02], [fd10, fd11, fd12], [fd20, fd21, fd22]];
                        let edot_v = if mat_kin == ElasticKinematicsIR::GreenLagrange {
                            let mut ed = [[0.0_f64; 3]; 3];
                            for i in 0..3 {
                                for j in 0..3 {
                                    let mut s = 0.0;
                                    for k in 0..3 {
                                        s += fdot[k][i] * f_mat[k][j] + f_mat[k][i] * fdot[k][j];
                                    }
                                    ed[i][j] = 0.5 * s;
                                }
                            }
                            [
                                ed[0][0],
                                ed[1][1],
                                ed[2][2],
                                2.0 * ed[1][2],
                                2.0 * ed[0][2],
                                2.0 * ed[0][1],
                            ]
                        } else {
                            [
                                fd00,
                                fd11,
                                fd22,
                                fd12 + fd21,
                                fd02 + fd20,
                                fd01 + fd10,
                            ]
                        };
                        for i in 0..6 {
                            let mut s = 0.0;
                            for j in 0..6 {
                                s += mat.eta_lab[i][j] * edot_v[j];
                            }
                            s_visc[i] = s;
                        }
                    }
                }

                // Magnetoelastic + drive + static prescribed stress loads.
                let mut s_mel = [0.0_f64; 6];
                let mut s_rot = [0.0_f64; 3];
                if include_external_loads && mag_src.is_some() && mat.is_ferromagnet {
                    let sm = mag_src.cell_symmetric_mel_stress(grid, c);
                    for i in 0..6 {
                        s_mel[i] = load_scale * sm[i];
                    }
                    if mat.include_lattice_rotation && grid.include_lattice_rotation {
                        let (er, sr) = mag_src.cell_melcher_rotational(grid, c, cache.cell_omega[c]);
                        e_mel_total += grid.vc * er;
                        for i in 0..3 {
                            s_rot[i] = load_scale * sr[i];
                        }
                    }
                    if mat.include_shape_rotation && grid.has_any_shape_rotation {
                        let (es, ss, sr) =
                            mag_src.cell_shape_rotation(grid, c, e_v, cache.cell_omega[c]);
                        e_mel_total += grid.vc * es;
                        for i in 0..6 {
                            s_mel[i] += load_scale * ss[i];
                        }
                        for i in 0..3 {
                            s_rot[i] += load_scale * sr[i];
                        }
                    }
                    // Symmetric MEL energy contribution
                    let mut em_sym = 0.0;
                    for i in 0..6 {
                        em_sym += sm[i] * e_v[i];
                    }
                    e_mel_total += grid.vc * em_sym;
                }
                cache.cell_mel_sym[c] = s_mel;
                cache.cell_mel_rot[c] = s_rot;

                let p_drv = if include_external_loads {
                    cell_drive_stress.map_or([0.0; 6], |d| d[c])
                } else {
                    [0.0; 6]
                };
                let p_load = if include_external_loads {
                    grid.prescribed_stress_load
                } else {
                    [0.0; 6]
                };
                let mut s_tot_v = [0.0_f64; 6];
                let mut psi_cell_contrib = psi_cell_el;
                if use_virieux_edge_split {
                    // Exact Virieux split for SmallStrain + Schoenberg:
                    // normal 3x3 + theta_c * delta_c_anis on cells, harmonic e.c_eff on edges.
                    let th = grid.theta_cell[c];
                    let mut s_cell_el = [0.0_f64; 6];
                    for i in 0..3 {
                        for j in 0..3 {
                            s_cell_el[i] += mat.c_lab[i][j] * e_v[j];
                        }
                    }
                    if mat.has_anisotropic_coupling {
                        for i in 0..6 {
                            for j in 0..6 {
                                s_cell_el[i] += th * mat.delta_c_anis[i][j] * e_v[j];
                            }
                        }
                    }
                    psi_cell_contrib = 0.0;
                    for i in 0..6 {
                        psi_cell_contrib += 0.5 * e_v[i] * s_cell_el[i];
                    }
                    let mut s_cell_visc = s_visc;
                    if has_vel && mat.has_viscosity {
                        let fd12 = if is_ps2d { 0.0 } else { avg4(&cache.edge_g1_dot[0], e_yz) };
                        let fd21 = if is_ps2d { 0.0 } else { avg4(&cache.edge_g2_dot[0], e_yz) };
                        let fd02 = if is_ps2d { 0.0 } else { avg4(&cache.edge_g1_dot[1], e_xz) };
                        let fd20 = if is_ps2d { 0.0 } else { avg4(&cache.edge_g2_dot[1], e_xz) };
                        let fd01 = avg4(&cache.edge_g1_dot[2], e_xy);
                        let fd10 = avg4(&cache.edge_g2_dot[2], e_xy);
                        s_cell_visc[3] -= mat.eta_lab[3][3] * (fd12 + fd21);
                        s_cell_visc[4] -= mat.eta_lab[4][4] * (fd02 + fd20);
                        s_cell_visc[5] -= mat.eta_lab[5][5] * (fd01 + fd10);
                    }
                    for i in 0..6 {
                        s_tot_v[i] = s_cell_el[i] + s_cell_visc[i] + s_mel[i]
                            + load_scale * (p_drv[i] - p_load[i]);
                    }
                } else {
                    for i in 0..6 {
                        s_tot_v[i] = s_el_v[i] + s_visc[i] + s_mel[i]
                            + load_scale * (p_drv[i] - p_load[i]);
                    }
                }

                let s_tot_m = voigt6_to_sym3(&s_tot_v);
                let mut p_mat = if mat_kin == ElasticKinematicsIR::GreenLagrange {
                    mul_3x3(&f_mat, &s_tot_m)
                } else {
                    s_tot_m
                };
                // Add antisymmetric rotational stress [yz, xz, xy] onto P_{pq}/P_{qp}
                p_mat[1][2] += s_rot[0];
                p_mat[2][1] -= s_rot[0];
                p_mat[0][2] += s_rot[1];
                p_mat[2][0] -= s_rot[1];
                p_mat[0][1] += s_rot[2];
                p_mat[1][0] -= s_rot[2];

                // Exact SO(3)-invariant edge shear hourglass stabilization (for Green-Lagrange);
                // in SmallStrain Virieux mode, harmonic e.c_eff is assembled directly on edges below.
                let mut psi_stab_c = 0.0_f64;
                let mut p_stab_diag = [0.0_f64; 3];
                let fams: [(usize, [usize; 4], usize, usize, usize); 3] = [
                    (0, e_yz, 1, 2, 3),
                    (1, e_xz, 0, 2, 4),
                    (2, e_xy, 0, 1, 5),
                ];
                for &(fam_i, e4, p_ax, q_ax, v_idx) in &fams {
                    if is_ps2d && fam_i != 2 {
                        continue;
                    }
                    if use_virieux_edge_split {
                        for &ek in &e4 {
                            edge_g1_force[fam_i][ek] += 0.25 * grid.vc * p_mat[p_ax][q_ax];
                            edge_g2_force[fam_i][ek] += 0.25 * grid.vc * p_mat[q_ax][p_ax];
                        }
                    } else {
                        let f_pp = if mat_kin == ElasticKinematicsIR::GreenLagrange {
                            f_mat[p_ax][p_ax]
                        } else {
                            1.0
                        };
                        let f_qq = if mat_kin == ElasticKinematicsIR::GreenLagrange {
                            f_mat[q_ax][q_ax]
                        } else {
                            1.0
                        };
                        let h_pq = h_mat[p_ax][q_ax];
                        let h_qp = h_mat[q_ax][p_ax];
                        let mu_stab = mat.c_lab[v_idx][v_idx];
                        for &ek in &e4 {
                            let dg1 = cache.edge_g1[fam_i][ek] - h_pq;
                            let dg2 = cache.edge_g2[fam_i][ek] - h_qp;
                            let dk = f_pp * dg1 + f_qq * dg2;
                            psi_stab_c += 0.125 * mu_stab * dk * dk;
                            let sk = 0.25 * grid.vc * mu_stab * dk;
                            edge_g1_force[fam_i][ek] += 0.25 * grid.vc * p_mat[p_ax][q_ax] + sk * f_pp;
                            edge_g2_force[fam_i][ek] += 0.25 * grid.vc * p_mat[q_ax][p_ax] + sk * f_qq;
                            if mat_kin == ElasticKinematicsIR::GreenLagrange {
                                p_stab_diag[p_ax] += sk * dg1;
                                p_stab_diag[q_ax] += sk * dg2;
                            }
                        }
                    }
                }

                cache.s_tot_mat[c] = s_tot_m;
                cache.d_mat[c] = d_mat;
                cache.e_voigt[c] = e_v;
                cache.s_voigt[c] = s_el_v;
                cache.p_mat[c] = if use_virieux_edge_split {
                    voigt6_to_sym3(&s_el_v)
                } else {
                    p_mat
                };
                cache.psi_cell[c] = psi_cell_contrib + psi_stab_c;
                e_el_bulk += grid.vc * (psi_cell_contrib + psi_stab_c);

                // Scatter normal 1st PK stress (+ stabilization normal derivative) to cell faces.
                let p00_eff = grid.vc * p_mat[0][0] + p_stab_diag[0];
                let p11_eff = grid.vc * p_mat[1][1] + p_stab_diag[1];
                let p22_eff = grid.vc * p_mat[2][2] + p_stab_diag[2];

                let (fx0, fx1) = grid.cell_normal_faces(0, ix, iy, iz);
                let sp_x0 = if grid.v22.has_schoenberg { grid.v22.face_to_split[0][fx0] } else { usize::MAX };
                if sp_x0 != usize::MAX {
                    f_split_out[sp_x0] += p00_eff * inv_dx;
                } else {
                    fx_out[fx0] += p00_eff * inv_dx;
                }
                fx_out[fx1] -= p00_eff * inv_dx;

                let (fy0, fy1) = grid.cell_normal_faces(1, ix, iy, iz);
                let sp_y0 = if grid.v22.has_schoenberg { grid.v22.face_to_split[1][fy0] } else { usize::MAX };
                if sp_y0 != usize::MAX {
                    f_split_out[sp_y0] += p11_eff * inv_dy;
                } else {
                    fy_out[fy0] += p11_eff * inv_dy;
                }
                fy_out[fy1] -= p11_eff * inv_dy;

                if !is_ps2d {
                    let (fz0, fz1) = grid.cell_normal_faces(2, ix, iy, iz);
                    let sp_z0 = if grid.v22.has_schoenberg { grid.v22.face_to_split[2][fz0] } else { usize::MAX };
                    if sp_z0 != usize::MAX {
                        f_split_out[sp_z0] += p22_eff * inv_dz;
                    } else {
                        fz_out[fz0] += p22_eff * inv_dz;
                    }
                    fz_out[fz1] -= p22_eff * inv_dz;
                }
            }
        }
    }

    // Pass 1a (Virieux SmallStrain mode): exact harmonic edge shear stiffness e.c_eff & viscosity e.eta_eff.
    if use_virieux_edge_split {
        for fam_i in 0..3 {
            if is_ps2d && fam_i != 2 {
                continue;
            }
            for (ei, e) in grid.edges[fam_i].iter().enumerate() {
                if e.kind == EdgeClosureKind::Air {
                    continue;
                }
                let gamma_e = cache.edge_g1[fam_i][ei] + cache.edge_g2[fam_i][ei];
                let shear_den = 0.5 * e.c_eff * gamma_e * gamma_e;
                e_el_bulk += e.volume * shear_den;
                for &c in &e.cells[..usize::from(e.n_mech)] {
                    cache.psi_cell[c] += 0.25 * shear_den;
                }
                let mut f_shear = e.volume * e.c_eff * gamma_e;
                if has_vel && grid.has_any_viscosity && e.eta_eff > 0.0 {
                    let gdot_e = cache.edge_g1_dot[fam_i][ei] + cache.edge_g2_dot[fam_i][ei];
                    f_shear += e.volume * e.eta_eff * gdot_e;
                }
                edge_g1_force[fam_i][ei] += f_shear;
                edge_g2_force[fam_i][ei] += f_shear;
            }
        }
    }

    // Pass 1b: CornerBothFree opposite-edge adjoint for `omega_opp = 0.5*(g1_opp - g2_opp)`.
    for fam_i in 0..3 {
        for (ei, e) in grid.edges[fam_i].iter().enumerate() {
            if e.kind == EdgeClosureKind::CornerBothFree && e.opp_edge_idx != usize::MAX {
                let dg = 0.5 * (edge_g1_force[fam_i][ei] - edge_g2_force[fam_i][ei]);
                edge_g1_force[fam_i][e.opp_edge_idx] += dg;
                edge_g2_force[fam_i][e.opp_edge_idx] -= dg;
            }
        }
    }

    // Pass 2: Scatter edge forces to faces, ghost residuals, and Schoenberg tangential slip residuals.
    let add_face_or_split = |axis: usize,
                             f_idx: usize,
                             val: f64,
                             is_split_dir: bool,
                             fx: &mut [f64],
                             fy: &mut [f64],
                             fz: &mut [f64],
                             fsp: &mut [f64]| {
        if is_split_dir && grid.v22.has_schoenberg {
            let sp = grid.v22.face_to_split[axis][f_idx];
            if sp != usize::MAX {
                let half = 0.5 * val;
                match axis {
                    0 => fx[f_idx] += half,
                    1 => fy[f_idx] += half,
                    2 => fz[f_idx] += half,
                    _ => unreachable!(),
                }
                fsp[sp] += half;
                return;
            }
        }
        match axis {
            0 => fx[f_idx] += val,
            1 => fy[f_idx] += val,
            2 => fz[f_idx] += val,
            _ => unreachable!(),
        }
    };

    for fam_i in 0..3 {
        let fam = match fam_i {
            0 => EdgeFamily::Yz,
            1 => EdgeFamily::Xz,
            2 => EdgeFamily::Xy,
            _ => unreachable!(),
        };
        let (p, q) = fam.axes();
        let inv_dq = 1.0 / grid.cell_m[q];
        let inv_dp = 1.0 / grid.cell_m[p];

        for (ei, e) in grid.edges[fam_i].iter().enumerate() {
            if e.kind == EdgeClosureKind::Air {
                continue;
            }
            let g1f = edge_g1_force[fam_i][ei];
            let g2f = edge_g2_force[fam_i][ei];
            let se_idx = if grid.v22.has_schoenberg {
                grid.v22.edge_to_slip[fam_i][ei]
            } else {
                usize::MAX
            };
            let split_q = se_idx != usize::MAX && grid.v22.slip_edges[se_idx].normal_is_q;
            let split_p = se_idx != usize::MAX && !grid.v22.slip_edges[se_idx].normal_is_q;

            // Slip residual from bulk elastic shear: dPsi_bulk/dw = -g_slip_force / h_axis.
            if se_idx != usize::MAX {
                let se = &grid.v22.slip_edges[se_idx];
                let gf = if se.normal_is_q { g1f } else { g2f };
                r_slip_out[se_idx] -= gf / se.h_axis;
            }

            let (tp_ext, tq_ext) = if include_external_loads {
                let mut tp = load_scale * e.static_t_p_on_q;
                let mut tq = load_scale * e.static_t_q_on_p;
                if let Some(dt) = dyn_ghost_tractions {
                    if e.ghost_idx != usize::MAX {
                        if e.ghost_idx < dt.t_p_on_q.len() {
                            tp += load_scale * dt.t_p_on_q[e.ghost_idx];
                        }
                        if e.ghost_idx < dt.t_q_on_p.len() {
                            tq += load_scale * dt.t_q_on_p[e.ghost_idx];
                        }
                    }
                }
                (tp, tq)
            } else {
                (0.0, 0.0)
            };

            match e.kind {
                EdgeClosureKind::Interior => {
                    let w1 = g1f * inv_dq;
                    add_face_or_split(p, e.fp_minus, w1, split_p, fx_out, fy_out, fz_out, f_split_out);
                    add_face_or_split(p, e.fp_plus, -w1, split_p, fx_out, fy_out, fz_out, f_split_out);
                    let w2 = g2f * inv_dp;
                    add_face_or_split(q, e.fq_minus, w2, split_q, fx_out, fy_out, fz_out, f_split_out);
                    add_face_or_split(q, e.fq_plus, -w2, split_q, fx_out, fy_out, fz_out, f_split_out);
                }
                EdgeClosureKind::DirichletQ => {
                    let w1 = 2.0 * g1f * inv_dq;
                    if e.fp_minus != usize::MAX {
                        add_face_or_split(p, e.fp_minus, w1, split_p, fx_out, fy_out, fz_out, f_split_out);
                    } else if e.fp_plus != usize::MAX {
                        add_face_or_split(p, e.fp_plus, -w1, split_p, fx_out, fy_out, fz_out, f_split_out);
                    }
                    if e.fq_minus != usize::MAX && e.fq_plus != usize::MAX {
                        let w2 = g2f * inv_dp;
                        add_face_or_split(q, e.fq_minus, w2, split_q, fx_out, fy_out, fz_out, f_split_out);
                        add_face_or_split(q, e.fq_plus, -w2, split_q, fx_out, fy_out, fz_out, f_split_out);
                    }
                }
                EdgeClosureKind::DirichletP => {
                    if e.fp_minus != usize::MAX && e.fp_plus != usize::MAX {
                        let w1 = g1f * inv_dq;
                        add_face_or_split(p, e.fp_minus, w1, split_p, fx_out, fy_out, fz_out, f_split_out);
                        add_face_or_split(p, e.fp_plus, -w1, split_p, fx_out, fy_out, fz_out, f_split_out);
                    }
                    let w2 = 2.0 * g2f * inv_dp;
                    if e.fq_minus != usize::MAX {
                        add_face_or_split(q, e.fq_minus, w2, split_q, fx_out, fy_out, fz_out, f_split_out);
                    } else if e.fq_plus != usize::MAX {
                        add_face_or_split(q, e.fq_plus, -w2, split_q, fx_out, fy_out, fz_out, f_split_out);
                    }
                }
                EdgeClosureKind::CornerBothDirichlet => {
                    let w1 = 2.0 * g1f * inv_dq;
                    if e.fp_minus != usize::MAX {
                        add_face_or_split(p, e.fp_minus, w1, split_p, fx_out, fy_out, fz_out, f_split_out);
                    } else if e.fp_plus != usize::MAX {
                        add_face_or_split(p, e.fp_plus, -w1, split_p, fx_out, fy_out, fz_out, f_split_out);
                    }
                    let w2 = 2.0 * g2f * inv_dp;
                    if e.fq_minus != usize::MAX {
                        add_face_or_split(q, e.fq_minus, w2, split_q, fx_out, fy_out, fz_out, f_split_out);
                    } else if e.fq_plus != usize::MAX {
                        add_face_or_split(q, e.fq_plus, -w2, split_q, fx_out, fy_out, fz_out, f_split_out);
                    }
                }
                EdgeClosureKind::GhostQ => {
                    r_ghost_out[e.ghost_idx] = g1f - e.volume * (e.sign_q as f64) * tp_ext;
                    if e.fq_minus != usize::MAX && e.fq_plus != usize::MAX {
                        let w2 = g2f * inv_dp;
                        add_face_or_split(q, e.fq_minus, w2, split_q, fx_out, fy_out, fz_out, f_split_out);
                        add_face_or_split(q, e.fq_plus, -w2, split_q, fx_out, fy_out, fz_out, f_split_out);
                    } else if e.fq_minus != usize::MAX {
                        let w2 = 2.0 * g2f * inv_dp;
                        add_face_or_split(q, e.fq_minus, w2, split_q, fx_out, fy_out, fz_out, f_split_out);
                    } else if e.fq_plus != usize::MAX {
                        let w2 = 2.0 * g2f * inv_dp;
                        add_face_or_split(q, e.fq_plus, -w2, split_q, fx_out, fy_out, fz_out, f_split_out);
                    }
                    if tp_ext != 0.0 {
                        let area_q = 2.0 * e.volume * inv_dq;
                        let fp_in = if e.fp_minus != usize::MAX { e.fp_minus } else { e.fp_plus };
                        if fp_in != usize::MAX {
                            add_face_or_split(p, fp_in, area_q * tp_ext, split_p, fx_out, fy_out, fz_out, f_split_out);
                        }
                    }
                }
                EdgeClosureKind::GhostP => {
                    r_ghost_out[e.ghost_idx] = g2f - e.volume * (e.sign_p as f64) * tq_ext;
                    if e.fp_minus != usize::MAX && e.fp_plus != usize::MAX {
                        let w1 = g1f * inv_dq;
                        add_face_or_split(p, e.fp_minus, w1, split_p, fx_out, fy_out, fz_out, f_split_out);
                        add_face_or_split(p, e.fp_plus, -w1, split_p, fx_out, fy_out, fz_out, f_split_out);
                    } else if e.fp_minus != usize::MAX {
                        let w1 = 2.0 * g1f * inv_dq;
                        add_face_or_split(p, e.fp_minus, w1, split_p, fx_out, fy_out, fz_out, f_split_out);
                    } else if e.fp_plus != usize::MAX {
                        let w1 = 2.0 * g1f * inv_dq;
                        add_face_or_split(p, e.fp_plus, -w1, split_p, fx_out, fy_out, fz_out, f_split_out);
                    }
                    if tq_ext != 0.0 {
                        let area_p = 2.0 * e.volume * inv_dp;
                        let fq_in = if e.fq_minus != usize::MAX { e.fq_minus } else { e.fq_plus };
                        if fq_in != usize::MAX {
                            add_face_or_split(q, fq_in, area_p * tq_ext, split_q, fx_out, fy_out, fz_out, f_split_out);
                        }
                    }
                }
                EdgeClosureKind::CornerBothFree => {
                    r_ghost_out[e.ghost_idx] = (g1f + g2f)
                        - e.volume * ((e.sign_q as f64) * tp_ext + (e.sign_p as f64) * tq_ext);
                    if tp_ext != 0.0 {
                        let area_q = 2.0 * e.volume * inv_dq;
                        let fp_in = if e.fp_minus != usize::MAX { e.fp_minus } else { e.fp_plus };
                        if fp_in != usize::MAX {
                            add_face_or_split(p, fp_in, area_q * tp_ext, split_p, fx_out, fy_out, fz_out, f_split_out);
                        }
                    }
                    if tq_ext != 0.0 {
                        let area_p = 2.0 * e.volume * inv_dp;
                        let fq_in = if e.fq_minus != usize::MAX { e.fq_minus } else { e.fq_plus };
                        if fq_in != usize::MAX {
                            add_face_or_split(q, fq_in, area_p * tq_ext, split_q, fx_out, fy_out, fz_out, f_split_out);
                        }
                    }
                }
                EdgeClosureKind::Air => {}
            }
        }
    }

    // Pass 3: Schoenberg interface spring + viscous dashpot forces & interface energy.
    let mut e_if = 0.0_f64;
    if grid.v22.has_schoenberg {
        for (sp, sf) in grid.v22.split_faces.iter().enumerate() {
            let u_m = match sf.axis {
                0 => ux[sf.face_idx],
                1 => uy[sf.face_idx],
                2 => uz[sf.face_idx],
                _ => unreachable!(),
            };
            let u_p = u_split_plus[sp];
            let wn = u_p - u_m;
            let mut t_n = sf.k_nn * wn;
            e_if += 0.5 * sf.area * sf.k_nn * wn * wn;

            // Optional off-diagonal lab coupling K_{n,t1}, K_{n,t2}
            let iface = &grid.v22.interfaces[sf.iface_idx];
            if iface.has_offdiag_k {
                for slot in 0..2 {
                    let cnt = sf.tan_slip_counts[slot] as usize;
                    if cnt == 0 {
                        continue;
                    }
                    let tax = sf.tan_axes[slot];
                    let k_nt = iface.k_lab[sf.axis][tax];
                    if k_nt == 0.0 {
                        continue;
                    }
                    let inv_cnt = 1.0 / (cnt as f64);
                    let mut w_avg = 0.0;
                    for k in 0..cnt {
                        let se = sf.tan_slip_edges[slot][k];
                        w_avg += edge_slip_w[se];
                        r_slip_out[se] += sf.area * inv_cnt * k_nt * wn;
                    }
                    w_avg *= inv_cnt;
                    t_n += k_nt * w_avg;
                    e_if += sf.area * k_nt * wn * w_avg;
                }
            }
            // Note: normal dashpot `d_nn * (v_p - v_m)` is applied when vx_opt is present.
            if let Some((vx, vy, vz, v_sp, _, _)) = vx_opt {
                if sf.d_nn > 0.0 {
                    let v_m = match sf.axis {
                        0 => vx[sf.face_idx],
                        1 => vy[sf.face_idx],
                        2 => vz[sf.face_idx],
                        _ => unreachable!(),
                    };
                    t_n += sf.d_nn * (v_sp[sp] - v_m);
                }
            }

            let fn_if = sf.area * t_n;
            match sf.axis {
                0 => fx_out[sf.face_idx] += fn_if,
                1 => fy_out[sf.face_idx] += fn_if,
                2 => fz_out[sf.face_idx] += fn_if,
                _ => unreachable!(),
            }
            f_split_out[sp] -= fn_if;
        }

        // Tangential spring + dashpot energy & slip residual on each interface shear edge.
        for (se_idx, se) in grid.v22.slip_edges.iter().enumerate() {
            let w = edge_slip_w[se_idx];
            let mut t_s = se.k_slip * w;
            e_if += 0.5 * se.area_e * se.k_slip * w * w;
            if let Some((_, _, _, _, w_dot, _)) = vx_opt {
                if se.d_slip > 0.0 {
                    t_s += se.d_slip * w_dot[se_idx];
                }
            }
            r_slip_out[se_idx] += se.area_e * t_s;
        }

        // Off-diagonal tangential-tangential lab coupling K_{t1, t2} across interface faces.
        if grid.v22.has_offdiag_interface {
            for sf in &grid.v22.split_faces {
                let iface = &grid.v22.interfaces[sf.iface_idx];
                if !iface.has_offdiag_k {
                    continue;
                }
                let k_12 = iface.k_lab[sf.tan_axes[0]][sf.tan_axes[1]];
                if k_12 == 0.0 {
                    continue;
                }
                let c0 = sf.tan_slip_counts[0] as usize;
                let c1 = sf.tan_slip_counts[1] as usize;
                if c0 == 0 || c1 == 0 {
                    continue;
                }
                let inv0 = 1.0 / (c0 as f64);
                let inv1 = 1.0 / (c1 as f64);
                let mut w0 = 0.0;
                let mut w1 = 0.0;
                for k in 0..c0 {
                    w0 += edge_slip_w[sf.tan_slip_edges[0][k]];
                }
                for k in 0..c1 {
                    w1 += edge_slip_w[sf.tan_slip_edges[1][k]];
                }
                w0 *= inv0;
                w1 *= inv1;
                e_if += sf.area * k_12 * w0 * w1;
                for k in 0..c0 {
                    r_slip_out[sf.tan_slip_edges[0][k]] += sf.area * inv0 * k_12 * w1;
                }
                for k in 0..c1 {
                    r_slip_out[sf.tan_slip_edges[1][k]] += sf.area * inv1 * k_12 * w0;
                }
            }
        }
    }

    // Pass 4: Static external normal boundary tractions & body forces, zeroing Dirichlet/air DOFs.
    if include_external_loads {
        let ax = grid.vc * inv_dx;
        for (i, f) in grid.faces_x.iter().enumerate() {
            if f.active && !f.is_dirichlet {
                fx_out[i] += load_scale * (f.static_body_force + ax * f.static_normal_traction);
            } else {
                fx_out[i] = 0.0;
            }
        }
        let ay = grid.vc * inv_dy;
        for (i, f) in grid.faces_y.iter().enumerate() {
            if f.active && !f.is_dirichlet {
                fy_out[i] += load_scale * (f.static_body_force + ay * f.static_normal_traction);
            } else {
                fy_out[i] = 0.0;
            }
        }
        if !is_ps2d {
            let az = grid.vc * inv_dz;
            for (i, f) in grid.faces_z.iter().enumerate() {
                if f.active && !f.is_dirichlet {
                    fz_out[i] += load_scale * (f.static_body_force + az * f.static_normal_traction);
                } else {
                    fz_out[i] = 0.0;
                }
            }
        } else {
            fz_out.fill(0.0);
        }
        for (sp, sf) in grid.v22.split_faces.iter().enumerate() {
            f_split_out[sp] += load_scale * sf.body_force_half;
        }
    } else {
        for (i, f) in grid.faces_x.iter().enumerate() {
            if !f.active || f.is_dirichlet {
                fx_out[i] = 0.0;
            }
        }
        for (i, f) in grid.faces_y.iter().enumerate() {
            if !f.active || f.is_dirichlet {
                fy_out[i] = 0.0;
            }
        }
        for (i, f) in grid.faces_z.iter().enumerate() {
            if !f.active || f.is_dirichlet || is_ps2d {
                fz_out[i] = 0.0;
            }
        }
    }

    if !min_j.is_finite() {
        min_j = 1.0;
    }
    Ok(V22EvalResult {
        e_el_bulk,
        e_if,
        e_mel: e_mel_total,
        min_jacobian: min_j,
        max_gl_strain: max_e,
    })
}

/// Apply exact consistent symmetric tangent Hessian `K_T(u, g, w) * (du, dg, dw)`
/// computed directly from `cache` (material tangent `K_M` + geometric stiffness `K_G` +
/// stabilization tangent `K_stab` + Schoenberg interface stiffness `K_if`).
#[allow(clippy::too_many_arguments)]
pub fn apply_v22_tangent_matvec(
    grid: &StaggeredVirieuxGrid,
    cache: &V22CellStateCache,
    dux: &[f64],
    duy: &[f64],
    duz: &[f64],
    du_split: &[f64],
    dw_slip: &[f64],
    dg_ghost: &[f64],
    dirichlet_scale: f64,
    out_kx: &mut [f64],
    out_ky: &mut [f64],
    out_kz: &mut [f64],
    out_ksplit: &mut [f64],
    out_kghost: &mut [f64],
    out_kslip: &mut [f64],
) {
    out_kx.fill(0.0);
    out_ky.fill(0.0);
    out_kz.fill(0.0);
    out_ksplit.fill(0.0);
    out_kghost.fill(0.0);
    out_kslip.fill(0.0);

    let is_ps2d = grid.layout == FdmMechanicalLayoutIR::PlaneStress2D;
    let use_virieux_edge_split = !grid.v22.has_green_lagrange;
    let inv_dx = 1.0 / grid.cell_m[0];
    let inv_dy = 1.0 / grid.cell_m[1];
    let inv_dz = 1.0 / grid.cell_m[2];

    let mut dg1 = [
        vec![0.0_f64; grid.edges[0].len()],
        vec![0.0_f64; grid.edges[1].len()],
        vec![0.0_f64; grid.edges[2].len()],
    ];
    let mut dg2 = [
        vec![0.0_f64; grid.edges[0].len()],
        vec![0.0_f64; grid.edges[1].len()],
        vec![0.0_f64; grid.edges[2].len()],
    ];
    compute_v22_edge_gradients(
        grid,
        dux,
        duy,
        duz,
        du_split,
        dw_slip,
        dg_ghost,
        dirichlet_scale,
        true,
        true,
        &mut dg1,
        &mut dg2,
    );

    let mut edge_dg1_f = [
        vec![0.0_f64; grid.edges[0].len()],
        vec![0.0_f64; grid.edges[1].len()],
        vec![0.0_f64; grid.edges[2].len()],
    ];
    let mut edge_dg2_f = [
        vec![0.0_f64; grid.edges[0].len()],
        vec![0.0_f64; grid.edges[1].len()],
        vec![0.0_f64; grid.edges[2].len()],
    ];

    for iz in 0..grid.nz {
        for iy in 0..grid.ny {
            for ix in 0..grid.nx {
                let c = grid.cell_idx(ix, iy, iz);
                let Some(mat) = grid.cell_material(c) else {
                    continue;
                };
                let mid_idx = (grid.material_id_mask[c] - 1) as usize;
                let mat_kin = grid
                    .v22
                    .mat_kinematics
                    .get(mid_idx)
                    .copied()
                    .unwrap_or(grid.v22.kinematics);

                let (dx0, dx1) = read_cell_normal_pair(grid, 0, ix, iy, iz, dux, du_split);
                let (dy0, dy1) = read_cell_normal_pair(grid, 1, ix, iy, iz, duy, du_split);
                let (dz0, dz1) = if is_ps2d {
                    (0.0, 0.0)
                } else {
                    read_cell_normal_pair(grid, 2, ix, iy, iz, duz, du_split)
                };
                let dh00 = (dx1 - dx0) * inv_dx;
                let dh11 = (dy1 - dy0) * inv_dy;
                let dh22 = if is_ps2d { 0.0 } else { (dz1 - dz0) * inv_dz };

                let e_yz = grid.cell_four_edges(EdgeFamily::Yz, ix, iy, iz);
                let e_xz = grid.cell_four_edges(EdgeFamily::Xz, ix, iy, iz);
                let e_xy = grid.cell_four_edges(EdgeFamily::Xy, ix, iy, iz);
                let avg4 = |arr: &[f64], ids: [usize; 4]| -> f64 {
                    0.25 * (arr[ids[0]] + arr[ids[1]] + arr[ids[2]] + arr[ids[3]])
                };
                let (dh12, dh21, dh02, dh20) = if is_ps2d {
                    (0.0, 0.0, 0.0, 0.0)
                } else {
                    (
                        avg4(&dg1[0], e_yz),
                        avg4(&dg2[0], e_yz),
                        avg4(&dg1[1], e_xz),
                        avg4(&dg2[1], e_xz),
                    )
                };
                let dh01 = avg4(&dg1[2], e_xy);
                let dh10 = avg4(&dg2[2], e_xy);
                let df = [[dh00, dh01, dh02], [dh10, dh11, dh12], [dh20, dh21, dh22]];

                let f_mat = &cache.f_mat[c];
                let d_mat = &cache.d_mat[c];
                let s_tot = &cache.s_tot_mat[c];
                let h_mat = &cache.cell_h[c];

                // dP = dF * S + F * dS (for GreenLagrange) or dS (for SmallStrain).
                let dp_mat = if mat_kin == ElasticKinematicsIR::GreenLagrange {
                    let mut de = [[0.0_f64; 3]; 3];
                    for i in 0..3 {
                        for j in 0..3 {
                            let mut s = 0.0;
                            for k in 0..3 {
                                s += df[k][i] * f_mat[k][j] + f_mat[k][i] * df[k][j];
                            }
                            de[i][j] = 0.5 * s;
                        }
                    }
                    let de_v = [
                        de[0][0],
                        de[1][1],
                        de[2][2],
                        2.0 * de[1][2],
                        2.0 * de[0][2],
                        2.0 * de[0][1],
                    ];
                    let mut ds_v = [0.0_f64; 6];
                    for i in 0..6 {
                        let mut s = 0.0;
                        for j in 0..6 {
                            s += d_mat[i][j] * de_v[j];
                        }
                        ds_v[i] = s;
                    }
                    let ds_m = voigt6_to_sym3(&ds_v);
                    let kg = mul_3x3(&df, s_tot);
                    let km = mul_3x3(f_mat, &ds_m);
                    [
                        [kg[0][0] + km[0][0], kg[0][1] + km[0][1], kg[0][2] + km[0][2]],
                        [kg[1][0] + km[1][0], kg[1][1] + km[1][1], kg[1][2] + km[1][2]],
                        [kg[2][0] + km[2][0], kg[2][1] + km[2][1], kg[2][2] + km[2][2]],
                    ]
                } else {
                    let de_v = [
                        dh00,
                        dh11,
                        dh22,
                        dh12 + dh21,
                        dh02 + dh20,
                        dh01 + dh10,
                    ];
                    let mut ds_v = [0.0_f64; 6];
                    if use_virieux_edge_split {
                        let th = grid.theta_cell[c];
                        for i in 0..3 {
                            for j in 0..3 {
                                ds_v[i] += mat.c_lab[i][j] * de_v[j];
                            }
                        }
                        if mat.has_anisotropic_coupling {
                            for i in 0..6 {
                                for j in 0..6 {
                                    ds_v[i] += th * mat.delta_c_anis[i][j] * de_v[j];
                                }
                            }
                        }
                    } else {
                        for i in 0..6 {
                            let mut s = 0.0;
                            for j in 0..6 {
                                s += d_mat[i][j] * de_v[j];
                            }
                            ds_v[i] = s;
                        }
                    }
                    voigt6_to_sym3(&ds_v)
                };

                // Exact 2nd derivative of hourglass stabilization Psi_stab (or Virieux edge split below).
                let mut dp_stab_diag = [0.0_f64; 3];
                let fams: [(usize, [usize; 4], usize, usize, usize); 3] = [
                    (0, e_yz, 1, 2, 3),
                    (1, e_xz, 0, 2, 4),
                    (2, e_xy, 0, 1, 5),
                ];
                for &(fam_i, e4, p_ax, q_ax, v_idx) in &fams {
                    if is_ps2d && fam_i != 2 {
                        continue;
                    }
                    if use_virieux_edge_split {
                        for &ek in &e4 {
                            edge_dg1_f[fam_i][ek] += 0.25 * grid.vc * dp_mat[p_ax][q_ax];
                            edge_dg2_f[fam_i][ek] += 0.25 * grid.vc * dp_mat[q_ax][p_ax];
                        }
                    } else {
                        let is_gl = mat_kin == ElasticKinematicsIR::GreenLagrange;
                        let f_pp = if is_gl { f_mat[p_ax][p_ax] } else { 1.0 };
                        let f_qq = if is_gl { f_mat[q_ax][q_ax] } else { 1.0 };
                        let df_pp = if is_gl { df[p_ax][p_ax] } else { 0.0 };
                        let df_qq = if is_gl { df[q_ax][q_ax] } else { 0.0 };
                        let h_pq = h_mat[p_ax][q_ax];
                        let h_qp = h_mat[q_ax][p_ax];
                        let dh_pq = df[p_ax][q_ax];
                        let dh_qp = df[q_ax][p_ax];
                        let mu_stab = mat.c_lab[v_idx][v_idx];
                        for &ek in &e4 {
                            let g1_diff = cache.edge_g1[fam_i][ek] - h_pq;
                            let g2_diff = cache.edge_g2[fam_i][ek] - h_qp;
                            let dg1_diff = dg1[fam_i][ek] - dh_pq;
                            let dg2_diff = dg2[fam_i][ek] - dh_qp;
                            let dk = f_pp * g1_diff + f_qq * g2_diff;
                            let d_dk = df_pp * g1_diff + f_pp * dg1_diff + df_qq * g2_diff + f_qq * dg2_diff;
                            let sk = 0.25 * grid.vc * mu_stab * dk;
                            let dsk = 0.25 * grid.vc * mu_stab * d_dk;
                            edge_dg1_f[fam_i][ek] += 0.25 * grid.vc * dp_mat[p_ax][q_ax] + dsk * f_pp + sk * df_pp;
                            edge_dg2_f[fam_i][ek] += 0.25 * grid.vc * dp_mat[q_ax][p_ax] + dsk * f_qq + sk * df_qq;
                            if is_gl {
                                dp_stab_diag[p_ax] += dsk * g1_diff + sk * dg1_diff;
                                dp_stab_diag[q_ax] += dsk * g2_diff + sk * dg2_diff;
                            }
                        }
                    }
                }

                // Scatter +d(dPsi/du) = +K_T * du (positive sign convention for K_T!).
                let dp00 = grid.vc * dp_mat[0][0] + dp_stab_diag[0];
                let dp11 = grid.vc * dp_mat[1][1] + dp_stab_diag[1];
                let dp22 = grid.vc * dp_mat[2][2] + dp_stab_diag[2];

                let (fx0, fx1) = grid.cell_normal_faces(0, ix, iy, iz);
                let sp_x0 = if grid.v22.has_schoenberg { grid.v22.face_to_split[0][fx0] } else { usize::MAX };
                if sp_x0 != usize::MAX {
                    out_ksplit[sp_x0] -= dp00 * inv_dx;
                } else {
                    out_kx[fx0] -= dp00 * inv_dx;
                }
                out_kx[fx1] += dp00 * inv_dx;

                let (fy0, fy1) = grid.cell_normal_faces(1, ix, iy, iz);
                let sp_y0 = if grid.v22.has_schoenberg { grid.v22.face_to_split[1][fy0] } else { usize::MAX };
                if sp_y0 != usize::MAX {
                    out_ksplit[sp_y0] -= dp11 * inv_dy;
                } else {
                    out_ky[fy0] -= dp11 * inv_dy;
                }
                out_ky[fy1] += dp11 * inv_dy;

                if !is_ps2d {
                    let (fz0, fz1) = grid.cell_normal_faces(2, ix, iy, iz);
                    let sp_z0 = if grid.v22.has_schoenberg { grid.v22.face_to_split[2][fz0] } else { usize::MAX };
                    if sp_z0 != usize::MAX {
                        out_ksplit[sp_z0] -= dp22 * inv_dz;
                    } else {
                        out_kz[fz0] -= dp22 * inv_dz;
                    }
                    out_kz[fz1] += dp22 * inv_dz;
                }
            }
        }
    }

    // Virieux harmonic edge shear tangent (SmallStrain mode).
    if use_virieux_edge_split {
        for fam_i in 0..3 {
            if is_ps2d && fam_i != 2 {
                continue;
            }
            for (ei, e) in grid.edges[fam_i].iter().enumerate() {
                if e.kind == EdgeClosureKind::Air {
                    continue;
                }
                let df_shear = e.volume * e.c_eff * (dg1[fam_i][ei] + dg2[fam_i][ei]);
                edge_dg1_f[fam_i][ei] += df_shear;
                edge_dg2_f[fam_i][ei] += df_shear;
            }
        }
    }

    // CornerBothFree opposite-edge adjoint on tangent.
    for fam_i in 0..3 {
        for (ei, e) in grid.edges[fam_i].iter().enumerate() {
            if e.kind == EdgeClosureKind::CornerBothFree && e.opp_edge_idx != usize::MAX {
                let ddg = 0.5 * (edge_dg1_f[fam_i][ei] - edge_dg2_f[fam_i][ei]);
                edge_dg1_f[fam_i][e.opp_edge_idx] += ddg;
                edge_dg2_f[fam_i][e.opp_edge_idx] -= ddg;
            }
        }
    }

    let add_k_face = |axis: usize,
                      f_idx: usize,
                      val: f64,
                      is_split_dir: bool,
                      kx: &mut [f64],
                      ky: &mut [f64],
                      kz: &mut [f64],
                      ksp: &mut [f64]| {
        if is_split_dir && grid.v22.has_schoenberg {
            let sp = grid.v22.face_to_split[axis][f_idx];
            if sp != usize::MAX {
                let half = 0.5 * val;
                match axis {
                    0 => kx[f_idx] += half,
                    1 => ky[f_idx] += half,
                    2 => kz[f_idx] += half,
                    _ => unreachable!(),
                }
                ksp[sp] += half;
                return;
            }
        }
        match axis {
            0 => kx[f_idx] += val,
            1 => ky[f_idx] += val,
            2 => kz[f_idx] += val,
            _ => unreachable!(),
        }
    };

    for fam_i in 0..3 {
        let fam = match fam_i {
            0 => EdgeFamily::Yz,
            1 => EdgeFamily::Xz,
            2 => EdgeFamily::Xy,
            _ => unreachable!(),
        };
        let (p, q) = fam.axes();
        let inv_dq = 1.0 / grid.cell_m[q];
        let inv_dp = 1.0 / grid.cell_m[p];

        for (ei, e) in grid.edges[fam_i].iter().enumerate() {
            if e.kind == EdgeClosureKind::Air {
                continue;
            }
            let g1f = edge_dg1_f[fam_i][ei];
            let g2f = edge_dg2_f[fam_i][ei];
            let se_idx = if grid.v22.has_schoenberg {
                grid.v22.edge_to_slip[fam_i][ei]
            } else {
                usize::MAX
            };
            let split_q = se_idx != usize::MAX && grid.v22.slip_edges[se_idx].normal_is_q;
            let split_p = se_idx != usize::MAX && !grid.v22.slip_edges[se_idx].normal_is_q;

            if se_idx != usize::MAX {
                let se = &grid.v22.slip_edges[se_idx];
                let gf = if se.normal_is_q { g1f } else { g2f };
                out_kslip[se_idx] -= gf / se.h_axis;
            }

            // Note: +d(dPsi/du) has OPPOSITE sign to -dPsi/du used in force assembly!
            match e.kind {
                EdgeClosureKind::Interior => {
                    let w1 = g1f * inv_dq;
                    add_k_face(p, e.fp_minus, -w1, split_p, out_kx, out_ky, out_kz, out_ksplit);
                    add_k_face(p, e.fp_plus, w1, split_p, out_kx, out_ky, out_kz, out_ksplit);
                    let w2 = g2f * inv_dp;
                    add_k_face(q, e.fq_minus, -w2, split_q, out_kx, out_ky, out_kz, out_ksplit);
                    add_k_face(q, e.fq_plus, w2, split_q, out_kx, out_ky, out_kz, out_ksplit);
                }
                EdgeClosureKind::DirichletQ => {
                    let w1 = 2.0 * g1f * inv_dq;
                    if e.fp_minus != usize::MAX {
                        add_k_face(p, e.fp_minus, -w1, split_p, out_kx, out_ky, out_kz, out_ksplit);
                    } else if e.fp_plus != usize::MAX {
                        add_k_face(p, e.fp_plus, w1, split_p, out_kx, out_ky, out_kz, out_ksplit);
                    }
                    if e.fq_minus != usize::MAX && e.fq_plus != usize::MAX {
                        let w2 = g2f * inv_dp;
                        add_k_face(q, e.fq_minus, -w2, split_q, out_kx, out_ky, out_kz, out_ksplit);
                        add_k_face(q, e.fq_plus, w2, split_q, out_kx, out_ky, out_kz, out_ksplit);
                    }
                }
                EdgeClosureKind::DirichletP => {
                    if e.fp_minus != usize::MAX && e.fp_plus != usize::MAX {
                        let w1 = g1f * inv_dq;
                        add_k_face(p, e.fp_minus, -w1, split_p, out_kx, out_ky, out_kz, out_ksplit);
                        add_k_face(p, e.fp_plus, w1, split_p, out_kx, out_ky, out_kz, out_ksplit);
                    }
                    let w2 = 2.0 * g2f * inv_dp;
                    if e.fq_minus != usize::MAX {
                        add_k_face(q, e.fq_minus, -w2, split_q, out_kx, out_ky, out_kz, out_ksplit);
                    } else if e.fq_plus != usize::MAX {
                        add_k_face(q, e.fq_plus, w2, split_q, out_kx, out_ky, out_kz, out_ksplit);
                    }
                }
                EdgeClosureKind::CornerBothDirichlet => {
                    let w1 = 2.0 * g1f * inv_dq;
                    if e.fp_minus != usize::MAX {
                        add_k_face(p, e.fp_minus, -w1, split_p, out_kx, out_ky, out_kz, out_ksplit);
                    } else if e.fp_plus != usize::MAX {
                        add_k_face(p, e.fp_plus, w1, split_p, out_kx, out_ky, out_kz, out_ksplit);
                    }
                    let w2 = 2.0 * g2f * inv_dp;
                    if e.fq_minus != usize::MAX {
                        add_k_face(q, e.fq_minus, -w2, split_q, out_kx, out_ky, out_kz, out_ksplit);
                    } else if e.fq_plus != usize::MAX {
                        add_k_face(q, e.fq_plus, w2, split_q, out_kx, out_ky, out_kz, out_ksplit);
                    }
                }
                EdgeClosureKind::GhostQ => {
                    out_kghost[e.ghost_idx] = g1f;
                    if e.fq_minus != usize::MAX && e.fq_plus != usize::MAX {
                        let w2 = g2f * inv_dp;
                        add_k_face(q, e.fq_minus, -w2, split_q, out_kx, out_ky, out_kz, out_ksplit);
                        add_k_face(q, e.fq_plus, w2, split_q, out_kx, out_ky, out_kz, out_ksplit);
                    } else if e.fq_minus != usize::MAX {
                        let w2 = 2.0 * g2f * inv_dp;
                        add_k_face(q, e.fq_minus, -w2, split_q, out_kx, out_ky, out_kz, out_ksplit);
                    } else if e.fq_plus != usize::MAX {
                        let w2 = 2.0 * g2f * inv_dp;
                        add_k_face(q, e.fq_plus, w2, split_q, out_kx, out_ky, out_kz, out_ksplit);
                    }
                }
                EdgeClosureKind::GhostP => {
                    out_kghost[e.ghost_idx] = g2f;
                    if e.fp_minus != usize::MAX && e.fp_plus != usize::MAX {
                        let w1 = g1f * inv_dq;
                        add_k_face(p, e.fp_minus, -w1, split_p, out_kx, out_ky, out_kz, out_ksplit);
                        add_k_face(p, e.fp_plus, w1, split_p, out_kx, out_ky, out_kz, out_ksplit);
                    } else if e.fp_minus != usize::MAX {
                        let w1 = 2.0 * g1f * inv_dq;
                        add_k_face(p, e.fp_minus, -w1, split_p, out_kx, out_ky, out_kz, out_ksplit);
                    } else if e.fp_plus != usize::MAX {
                        let w1 = 2.0 * g1f * inv_dq;
                        add_k_face(p, e.fp_plus, w1, split_p, out_kx, out_ky, out_kz, out_ksplit);
                    }
                }
                EdgeClosureKind::CornerBothFree => {
                    out_kghost[e.ghost_idx] = g1f + g2f;
                }
                EdgeClosureKind::Air => {}
            }
        }
    }

    // Schoenberg interface spring tangent stiffness (+K_if * dw).
    if grid.v22.has_schoenberg {
        for (sp, sf) in grid.v22.split_faces.iter().enumerate() {
            let du_m = match sf.axis {
                0 => dux[sf.face_idx],
                1 => duy[sf.face_idx],
                2 => duz[sf.face_idx],
                _ => unreachable!(),
            };
            let dwn = du_split[sp] - du_m;
            let mut dt_n = sf.k_nn * dwn;
            let iface = &grid.v22.interfaces[sf.iface_idx];
            if iface.has_offdiag_k {
                for slot in 0..2 {
                    let cnt = sf.tan_slip_counts[slot] as usize;
                    if cnt == 0 {
                        continue;
                    }
                    let k_nt = iface.k_lab[sf.axis][sf.tan_axes[slot]];
                    if k_nt == 0.0 {
                        continue;
                    }
                    let inv_cnt = 1.0 / (cnt as f64);
                    let mut dw_avg = 0.0;
                    for k in 0..cnt {
                        let se = sf.tan_slip_edges[slot][k];
                        dw_avg += dw_slip[se];
                        out_kslip[se] += sf.area * inv_cnt * k_nt * dwn;
                    }
                    dt_n += k_nt * (dw_avg * inv_cnt);
                }
            }
            let dfn = sf.area * dt_n;
            match sf.axis {
                0 => out_kx[sf.face_idx] -= dfn,
                1 => out_ky[sf.face_idx] -= dfn,
                2 => out_kz[sf.face_idx] -= dfn,
                _ => unreachable!(),
            }
            out_ksplit[sp] += dfn;
        }
        for (se_idx, se) in grid.v22.slip_edges.iter().enumerate() {
            out_kslip[se_idx] += se.area_e * se.k_slip * dw_slip[se_idx];
        }
        if grid.v22.has_offdiag_interface {
            for sf in &grid.v22.split_faces {
                let iface = &grid.v22.interfaces[sf.iface_idx];
                if !iface.has_offdiag_k {
                    continue;
                }
                let k_12 = iface.k_lab[sf.tan_axes[0]][sf.tan_axes[1]];
                if k_12 == 0.0 {
                    continue;
                }
                let c0 = sf.tan_slip_counts[0] as usize;
                let c1 = sf.tan_slip_counts[1] as usize;
                if c0 == 0 || c1 == 0 {
                    continue;
                }
                let inv0 = 1.0 / (c0 as f64);
                let inv1 = 1.0 / (c1 as f64);
                let mut dw0 = 0.0;
                let mut dw1 = 0.0;
                for k in 0..c0 {
                    dw0 += dw_slip[sf.tan_slip_edges[0][k]];
                }
                for k in 0..c1 {
                    dw1 += dw_slip[sf.tan_slip_edges[1][k]];
                }
                dw0 *= inv0;
                dw1 *= inv1;
                for k in 0..c0 {
                    out_kslip[sf.tan_slip_edges[0][k]] += sf.area * inv0 * k_12 * dw1;
                }
                for k in 0..c1 {
                    out_kslip[sf.tan_slip_edges[1][k]] += sf.area * inv1 * k_12 * dw0;
                }
            }
        }
    }

    // Zero Dirichlet & air rows.
    for (i, f) in grid.faces_x.iter().enumerate() {
        if !f.active || f.is_dirichlet {
            out_kx[i] = 0.0;
        }
    }
    for (i, f) in grid.faces_y.iter().enumerate() {
        if !f.active || f.is_dirichlet {
            out_ky[i] = 0.0;
        }
    }
    for (i, f) in grid.faces_z.iter().enumerate() {
        if !f.active || f.is_dirichlet || is_ps2d {
            out_kz[i] = 0.0;
        }
    }
}

/// Approximate positive Jacobi diagonal of `K_T` across `(ux, uy, uz, u_split, ghost, slip)`.
fn compute_v22_tangent_diagonal(
    grid: &StaggeredVirieuxGrid,
    dx_out: &mut [f64],
    dy_out: &mut [f64],
    dz_out: &mut [f64],
    dsp_out: &mut [f64],
    dg_out: &mut [f64],
    dslip_out: &mut [f64],
) {
    let (bx, by, bz) = grid.approximate_stiffness_diagonal();
    dx_out.copy_from_slice(&bx);
    dy_out.copy_from_slice(&by);
    dz_out.copy_from_slice(&bz);
    dsp_out.fill(0.0);
    dg_out.fill(0.0);
    dslip_out.fill(0.0);

    for (sp, sf) in grid.v22.split_faces.iter().enumerate() {
        let c_p = grid
            .cell_material(sf.c_plus)
            .map_or(1.0, |m| m.c_lab[sf.axis][sf.axis]);
        let k_if = sf.area * sf.k_nn;
        dsp_out[sp] = sf.area * c_p / sf.h_axis + k_if;
        match sf.axis {
            0 => dx_out[sf.face_idx] += k_if,
            1 => dy_out[sf.face_idx] += k_if,
            2 => dz_out[sf.face_idx] += k_if,
            _ => unreachable!(),
        }
    }
    for (gi, &(fam_i, ei)) in grid.ghost_edges.iter().enumerate() {
        let e = &grid.edges[fam_i][ei];
        let mult = if e.kind == EdgeClosureKind::CornerBothFree { 4.0 } else { 1.0 };
        dg_out[gi] = (mult * e.volume * e.c_eff).max(1.0e-30);
    }
    for (se_idx, se) in grid.v22.slip_edges.iter().enumerate() {
        dslip_out[se_idx] = (se.area_e * (se.k_slip + se.c_harm / se.h_axis)).max(1.0e-30);
    }
}

// ============================================================================
// Coupled Rigid-Body-Mode Nullspace Projection & Symmetric PCG / MINRES
// ============================================================================

#[derive(Clone)]
struct V22PackedVec {
    ux: Vec<f64>,
    uy: Vec<f64>,
    uz: Vec<f64>,
    usp: Vec<f64>,
    g: Vec<f64>,
    w: Vec<f64>,
}

impl V22PackedVec {
    fn zeros(grid: &StaggeredVirieuxGrid) -> Self {
        Self {
            ux: vec![0.0; grid.n_fx],
            uy: vec![0.0; grid.n_fy],
            uz: vec![0.0; grid.n_fz],
            usp: vec![0.0; grid.v22.split_faces.len()],
            g: vec![0.0; grid.ghost_edges.len()],
            w: vec![0.0; grid.v22.slip_edges.len()],
        }
    }

    fn dot(&self, other: &Self) -> f64 {
        let mut s = 0.0_f64;
        for (a, b) in self.ux.iter().zip(&other.ux) { s += a * b; }
        for (a, b) in self.uy.iter().zip(&other.uy) { s += a * b; }
        for (a, b) in self.uz.iter().zip(&other.uz) { s += a * b; }
        for (a, b) in self.usp.iter().zip(&other.usp) { s += a * b; }
        for (a, b) in self.g.iter().zip(&other.g) { s += a * b; }
        for (a, b) in self.w.iter().zip(&other.w) { s += a * b; }
        s
    }

    fn norm(&self) -> f64 {
        self.dot(self).sqrt()
    }

    fn fill(&mut self, v: f64) {
        self.ux.fill(v);
        self.uy.fill(v);
        self.uz.fill(v);
        self.usp.fill(v);
        self.g.fill(v);
        self.w.fill(v);
    }

    fn axpy(&mut self, alpha: f64, x: &Self) {
        for (y, &xv) in self.ux.iter_mut().zip(&x.ux) { *y += alpha * xv; }
        for (y, &xv) in self.uy.iter_mut().zip(&x.uy) { *y += alpha * xv; }
        for (y, &xv) in self.uz.iter_mut().zip(&x.uz) { *y += alpha * xv; }
        for (y, &xv) in self.usp.iter_mut().zip(&x.usp) { *y += alpha * xv; }
        for (y, &xv) in self.g.iter_mut().zip(&x.g) { *y += alpha * xv; }
        for (y, &xv) in self.w.iter_mut().zip(&x.w) { *y += alpha * xv; }
    }

    fn scale(&mut self, alpha: f64) {
        for y in &mut self.ux { *y *= alpha; }
        for y in &mut self.uy { *y *= alpha; }
        for y in &mut self.uz { *y *= alpha; }
        for y in &mut self.usp { *y *= alpha; }
        for y in &mut self.g { *y *= alpha; }
        for y in &mut self.w { *y *= alpha; }
    }
}

/// Build orthonormal RBM nullspace modes (translations + deformed-frame infinitesimal rotations)
/// on active free components, setting `usp[sp] = u_axis[face]` so `[[u]] = 0` on every RBM!
fn build_v22_rbm_modes(
    grid: &StaggeredVirieuxGrid,
    cache: &V22CellStateCache,
    ux: &[f64],
    uy: &[f64],
    uz: &[f64],
) -> Vec<V22PackedVec> {
    let is_ps2d = grid.layout == FdmMechanicalLayoutIR::PlaneStress2D;
    let face_comp = |info: &super::staggered_grid::FaceDofInfo| -> usize {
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
    };
    let fx_comp: Vec<usize> = grid.faces_x.iter().map(face_comp).collect();
    let fy_comp: Vec<usize> = grid.faces_y.iter().map(face_comp).collect();
    let fz_comp: Vec<usize> = grid.faces_z.iter().map(face_comp).collect();

    let h_min = grid.cell_m[0].min(grid.cell_m[1]).min(grid.cell_m[2]).max(1.0e-30);
    let c_max = grid
        .materials
        .iter()
        .map(|m| m.c_lab[0][0].max(m.c_lab[1][1]).max(m.c_lab[2][2]))
        .fold(1.0_f64, f64::max);
    let k_scale = c_max * grid.vc / (h_min * h_min);

    let mut modes: Vec<V22PackedVec> = Vec::new();
    let mut kv = V22PackedVec::zeros(grid);

    for comp in 0..grid.n_components {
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
        let cand_kinds: &[u8] = if is_ps2d { &[0, 1, 5] } else { &[0, 1, 2, 3, 4, 5] };
        let mut comp_modes: Vec<V22PackedVec> = Vec::new();

        for &kind in cand_kinds {
            let mut v = V22PackedVec::zeros(grid);
            match kind {
                0 => {
                    for i in 0..grid.n_fx {
                        if fx_comp[i] == comp { v.ux[i] = 1.0; }
                    }
                }
                1 => {
                    for i in 0..grid.n_fy {
                        if fy_comp[i] == comp { v.uy[i] = 1.0; }
                    }
                }
                2 => {
                    for i in 0..grid.n_fz {
                        if fz_comp[i] == comp { v.uz[i] = 1.0; }
                    }
                }
                3 => {
                    // Rx about deformed x = X + u (only axis-aligned translation/rotation if small;
                    // exact for roller_x and traction-free states).
                    for i in 0..grid.n_fy {
                        if fy_comp[i] == comp {
                            let p = grid.face_position(1, i);
                            v.uy[i] = -(p[2] - center[2]) / span;
                        }
                    }
                    for i in 0..grid.n_fz {
                        if fz_comp[i] == comp {
                            let p = grid.face_position(2, i);
                            v.uz[i] = (p[1] - center[1]) / span;
                        }
                    }
                }
                4 => {
                    for i in 0..grid.n_fx {
                        if fx_comp[i] == comp {
                            let p = grid.face_position(0, i);
                            v.ux[i] = (p[2] - center[2]) / span;
                        }
                    }
                    for i in 0..grid.n_fz {
                        if fz_comp[i] == comp {
                            let p = grid.face_position(2, i);
                            v.uz[i] = -(p[0] - center[0]) / span;
                        }
                    }
                }
                5 => {
                    for i in 0..grid.n_fx {
                        if fx_comp[i] == comp {
                            let p = grid.face_position(0, i);
                            v.ux[i] = -(p[1] - center[1]) / span;
                        }
                    }
                    for i in 0..grid.n_fy {
                        if fy_comp[i] == comp {
                            let p = grid.face_position(1, i);
                            v.uy[i] = (p[0] - center[0]) / span;
                        }
                    }
                }
                _ => {}
            }
            for (sp, sf) in grid.v22.split_faces.iter().enumerate() {
                v.usp[sp] = match sf.axis {
                    0 => v.ux[sf.face_idx],
                    1 => v.uy[sf.face_idx],
                    2 => v.uz[sf.face_idx],
                    _ => 0.0,
                };
            }
            // Note: for rotational modes, set ghost g1/g2 consistently on free faces so K_T * v == 0.
            if kind >= 3 {
                for (gi, &(fam_i, ei)) in grid.ghost_edges.iter().enumerate() {
                    let e = &grid.edges[fam_i][ei];
                    let (p, q) = e.family.axes();
                    // Check if any incident cell belongs to `comp`
                    let mut in_comp = false;
                    for k in 0..(e.n_mech as usize) {
                        if grid.cell_component[e.cells[k]] == comp {
                            in_comp = true;
                        }
                    }
                    if !in_comp {
                        continue;
                    }
                    let rot_grad = |a: usize, b: usize| -> f64 {
                        match (kind, a, b) {
                            (3, 1, 2) => -1.0 / span,
                            (3, 2, 1) => 1.0 / span,
                            (4, 0, 2) => 1.0 / span,
                            (4, 2, 0) => -1.0 / span,
                            (5, 0, 1) => -1.0 / span,
                            (5, 1, 0) => 1.0 / span,
                            _ => 0.0,
                        }
                    };
                    v.g[gi] = match e.kind {
                        EdgeClosureKind::GhostQ => rot_grad(p, q),
                        EdgeClosureKind::GhostP => rot_grad(q, p),
                        EdgeClosureKind::CornerBothFree => 0.5 * (rot_grad(p, q) + rot_grad(q, p)),
                        _ => 0.0,
                    };
                }
            }

            let _ = (ux, uy, uz);
            for b in &comp_modes {
                let d = v.dot(b);
                v.axpy(-d, b);
            }
            let nrm = v.norm();
            if nrm <= 1.0e-12 {
                continue;
            }
            v.scale(1.0 / nrm);

            // Check whether `v` is truly in the kernel of K_T!
            apply_v22_tangent_matvec(
                grid, cache, &v.ux, &v.uy, &v.uz, &v.usp, &v.w, &v.g, 0.0,
                &mut kv.ux, &mut kv.uy, &mut kv.uz, &mut kv.usp, &mut kv.g, &mut kv.w,
            );
            let rayleigh = v.dot(&kv).abs();
            let res_nrm = kv.norm();
            if rayleigh <= 1.0e-10 * k_scale && res_nrm <= 1.0e-8 * k_scale {
                comp_modes.push(v);
            }
        }
        modes.extend(comp_modes);
    }
    modes
}

#[inline]
fn project_rbm(modes: &[V22PackedVec], vec: &mut V22PackedVec) {
    for m in modes {
        let d = vec.dot(m);
        vec.axpy(-d, m);
    }
}

/// Solve symmetric linear system `A x = b` via Jacobi-preconditioned Projected CG (with automatic
/// MINRES-like fallback if negative curvature is encountered under large compression!).
fn solve_v22_linear_system<FMatvec>(
    grid: &StaggeredVirieuxGrid,
    matvec: FMatvec,
    diag: &V22PackedVec,
    rbm: &[V22PackedVec],
    rhs: &V22PackedVec,
    rtol: f64,
    max_iters: usize,
    sol: &mut V22PackedVec,
) -> Result<(usize, f64), EngineError>
where
    FMatvec: Fn(&V22PackedVec, &mut V22PackedVec),
{
    sol.fill(0.0);
    let mut b = V22PackedVec {
        ux: rhs.ux.clone(),
        uy: rhs.uy.clone(),
        uz: rhs.uz.clone(),
        usp: rhs.usp.clone(),
        g: rhs.g.clone(),
        w: rhs.w.clone(),
    };
    project_rbm(rbm, &mut b);
    let b_norm = b.norm();
    if b_norm <= 1.0e-300 {
        return Ok((0, 0.0));
    }

    let apply_precond = |r: &V22PackedVec, z: &mut V22PackedVec| {
        for i in 0..r.ux.len() { z.ux[i] = if diag.ux[i] > 1.0e-30 { r.ux[i] / diag.ux[i] } else { 0.0 }; }
        for i in 0..r.uy.len() { z.uy[i] = if diag.uy[i] > 1.0e-30 { r.uy[i] / diag.uy[i] } else { 0.0 }; }
        for i in 0..r.uz.len() { z.uz[i] = if diag.uz[i] > 1.0e-30 { r.uz[i] / diag.uz[i] } else { 0.0 }; }
        for i in 0..r.usp.len() { z.usp[i] = if diag.usp[i] > 1.0e-30 { r.usp[i] / diag.usp[i] } else { 0.0 }; }
        for i in 0..r.g.len() { z.g[i] = if diag.g[i] > 1.0e-30 { r.g[i] / diag.g[i] } else { 0.0 }; }
        for i in 0..r.w.len() { z.w[i] = if diag.w[i] > 1.0e-30 { r.w[i] / diag.w[i] } else { 0.0 }; }
        project_rbm(rbm, z);
    };

    let mut r = V22PackedVec {
        ux: b.ux.clone(),
        uy: b.uy.clone(),
        uz: b.uz.clone(),
        usp: b.usp.clone(),
        g: b.g.clone(),
        w: b.w.clone(),
    };
    let mut z = V22PackedVec::zeros(grid);
    apply_precond(&r, &mut z);
    let mut p = V22PackedVec {
        ux: z.ux.clone(),
        uy: z.uy.clone(),
        uz: z.uz.clone(),
        usp: z.usp.clone(),
        g: z.g.clone(),
        w: z.w.clone(),
    };
    let mut ap = V22PackedVec::zeros(grid);
    let mut rz = r.dot(&z);
    let mut rel = 1.0_f64;
    let mut iters = 0usize;

    for iter in 0..max_iters {
        iters = iter + 1;
        matvec(&p, &mut ap);
        project_rbm(rbm, &mut ap);
        let pap = p.dot(&ap);
        if !pap.is_finite() || pap.abs() <= 1.0e-300 {
            break;
        }
        if pap <= 0.0 {
            // Indefinite tangent under extreme compression: take small damped steepest descent step.
            sol.axpy(1.0e-2 / (pap.abs() / p.dot(&p)).max(1.0), &z);
            project_rbm(rbm, sol);
            break;
        }
        let alpha = rz / pap;
        sol.axpy(alpha, &p);
        r.axpy(-alpha, &ap);
        project_rbm(rbm, &mut r);
        rel = r.norm() / b_norm;
        if rel <= rtol {
            project_rbm(rbm, sol);
            return Ok((iters, rel));
        }
        apply_precond(&r, &mut z);
        let rz_new = r.dot(&z);
        if !rz_new.is_finite() || rz.abs() <= 1.0e-300 {
            break;
        }
        let beta = rz_new / rz;
        p.scale(beta);
        p.axpy(1.0, &z);
        project_rbm(rbm, &mut p);
        rz = rz_new;
    }
    project_rbm(rbm, sol);
    Ok((iters, rel))
}

/// Solve ONLY the auxiliary `(gl_ghost_g, edge_slip_w)` equilibrium for fixed displacement `(u, u_split_plus)`!
/// Used before force evaluation in explicit Velocity-Verlet and before observable/energy reconstruction.
#[allow(clippy::too_many_arguments)]
pub fn solve_v22_auxiliary_closure(
    grid: &StaggeredVirieuxGrid,
    ux: &[f64],
    uy: &[f64],
    uz: &[f64],
    u_split_plus: &[f64],
    vx_opt: Option<(&[f64], &[f64], &[f64], &[f64], &[f64], &[f64])>,
    mag_src: MechanicalMagneticSource<'_>,
    cell_drive_stress: Option<&[[f64; 6]]>,
    dyn_ghost_tractions: Option<&DynamicGhostTractions>,
    load_scale: f64,
    include_external_loads: bool,
    solve_all_slip: bool,
    edge_slip_w: &mut [f64],
    gl_ghost_g: &mut [f64],
    cache: &mut V22CellStateCache,
) -> Result<V22EvalResult, EngineError> {
    let ng = grid.ghost_edges.len();
    // Keep viscous jumps in the physical residual, but constrain their Newton increment.
    let slips = &grid.v22.slip_edges;
    let nw = if solve_all_slip {
        slips.len()
    } else {
        slips.iter().filter(|se| !se.has_viscous_memory()).count()
    };
    let solve_slip = nw > 0;
    let project_slip = |vector: &mut [f64]| {
        if !solve_all_slip {
            for (entry, edge) in vector.iter_mut().zip(slips) {
                if edge.has_viscous_memory() {
                    *entry = 0.0;
                }
            }
        }
    };
    let mut fx = vec![0.0_f64; grid.n_fx];
    let mut fy = vec![0.0_f64; grid.n_fy];
    let mut fz = vec![0.0_f64; grid.n_fz];
    let mut fsp = vec![0.0_f64; grid.v22.split_faces.len()];
    let mut rg = vec![0.0_f64; ng];
    let mut rw = vec![0.0_f64; grid.v22.slip_edges.len()];

    // Seed uninitialized Green-Lagrange ghost variables from adjacent interior edges so large
    // 3D rotations (including 90-180 deg oblique rotations) start inside J > 0!
    if ng > 0 && grid.v22.has_green_lagrange && gl_ghost_g.iter().all(|&v| v == 0.0) {
        let mut g1_tmp = [Vec::new(), Vec::new(), Vec::new()];
        let mut g2_tmp = [Vec::new(), Vec::new(), Vec::new()];
        compute_v22_edge_gradients(
            grid, ux, uy, uz, u_split_plus, edge_slip_w, gl_ghost_g,
            load_scale, true, true, &mut g1_tmp, &mut g2_tmp,
        );
        for (gi, &(fam_i, ei)) in grid.ghost_edges.iter().enumerate() {
            let e = &grid.edges[fam_i][ei];
            if e.n_mech == 0 {
                continue;
            }
            let c0 = e.cells[0];
            let ix = c0 % grid.nx;
            let iy = (c0 / grid.nx) % grid.ny;
            let iz = c0 / (grid.nx * grid.ny);
            let fam = match fam_i {
                0 => EdgeFamily::Yz,
                1 => EdgeFamily::Xz,
                2 => EdgeFamily::Xy,
                _ => unreachable!(),
            };
            let e4 = grid.cell_four_edges(fam, ix, iy, iz);
            match e.kind {
                EdgeClosureKind::GhostQ => {
                    let mut sum = 0.0;
                    let mut cnt = 0usize;
                    for &ek in &e4 {
                        let ek_kind = grid.edges[fam_i][ek].kind;
                        if ek_kind != EdgeClosureKind::GhostQ
                            && ek_kind != EdgeClosureKind::CornerBothFree
                            && ek_kind != EdgeClosureKind::Air
                        {
                            sum += g1_tmp[fam_i][ek];
                            cnt += 1;
                        }
                    }
                    gl_ghost_g[gi] = if cnt > 0 { sum / (cnt as f64) } else { -g2_tmp[fam_i][ei] };
                }
                EdgeClosureKind::GhostP => {
                    let mut sum = 0.0;
                    let mut cnt = 0usize;
                    for &ek in &e4 {
                        let ek_kind = grid.edges[fam_i][ek].kind;
                        if ek_kind != EdgeClosureKind::GhostP
                            && ek_kind != EdgeClosureKind::CornerBothFree
                            && ek_kind != EdgeClosureKind::Air
                        {
                            sum += g2_tmp[fam_i][ek];
                            cnt += 1;
                        }
                    }
                    gl_ghost_g[gi] = if cnt > 0 { sum / (cnt as f64) } else { -g1_tmp[fam_i][ei] };
                }
                EdgeClosureKind::CornerBothFree => {
                    if e.opp_edge_idx != usize::MAX {
                        gl_ghost_g[gi] = 0.5 * (g1_tmp[fam_i][e.opp_edge_idx] + g2_tmp[fam_i][e.opp_edge_idx]);
                    }
                }
                _ => {}
            }
        }
    }

    let mut eval = evaluate_v22_forces_and_residuals(
        grid, ux, uy, uz, u_split_plus, edge_slip_w, gl_ghost_g,
        vx_opt, mag_src, cell_drive_stress, dyn_ghost_tractions,
        load_scale, include_external_loads, cache,
        &mut fx, &mut fy, &mut fz, &mut fsp, &mut rg, &mut rw,
    )?;
    if ng == 0 && nw == 0 {
        return Ok(eval);
    }

    let zero_x = vec![0.0_f64; grid.n_fx];
    let zero_y = vec![0.0_f64; grid.n_fy];
    let zero_z = vec![0.0_f64; grid.n_fz];
    let zero_sp = vec![0.0_f64; grid.v22.split_faces.len()];
    let mut dg_diag = vec![0.0_f64; ng];
    let mut dw_diag = vec![0.0_f64; grid.v22.slip_edges.len()];
    let mut tmp_dx = vec![0.0_f64; grid.n_fx];
    let mut tmp_dy = vec![0.0_f64; grid.n_fy];
    let mut tmp_dz = vec![0.0_f64; grid.n_fz];
    let mut tmp_dsp = vec![0.0_f64; grid.v22.split_faces.len()];
    compute_v22_tangent_diagonal(
        grid, &mut tmp_dx, &mut tmp_dy, &mut tmp_dz, &mut tmp_dsp, &mut dg_diag, &mut dw_diag,
    );

    let max_newton = if grid.v22.has_green_lagrange { 15 } else { 2 };
    for _ in 0..max_newton {
        project_slip(&mut rw);
        let mut max_aux_err = 0.0_f64;
        for i in 0..ng {
            max_aux_err = max_aux_err.max(rg[i].abs() / dg_diag[i].max(1.0e-300));
        }
        if solve_slip {
            for (i, se) in grid.v22.slip_edges.iter().enumerate() {
                let denom = (dw_diag[i] * se.h_axis).max(1.0e-300);
                max_aux_err = max_aux_err.max(rw[i].abs() / denom);
            }
        }
        if max_aux_err <= 1.0e-13 {
            break;
        }
        // Solve reduced symmetric SPD system on `(dg, dw)` via Jacobi PCG.
        let mut r_g: Vec<f64> = rg.iter().map(|&v| -v).collect();
        let mut r_w: Vec<f64> = if solve_slip { rw.iter().map(|&v| -v).collect() } else { vec![0.0; grid.v22.slip_edges.len()] };
        let b_norm = (r_g.iter().map(|v| v * v).sum::<f64>() + r_w.iter().map(|v| v * v).sum::<f64>()).sqrt();
        if b_norm <= 1.0e-300 {
            break;
        }
        let mut z_g: Vec<f64> = r_g.iter().zip(&dg_diag).map(|(&rv, &dv)| rv / dv).collect();
        let mut z_w: Vec<f64> = r_w.iter().zip(&dw_diag).map(|(&rv, &dv)| if solve_slip { rv / dv } else { 0.0 }).collect();
        let mut p_g = z_g.clone();
        let mut p_w = z_w.clone();
        let mut sol_g = vec![0.0_f64; ng];
        let mut sol_w = vec![0.0_f64; grid.v22.slip_edges.len()];
        let mut ap_g = vec![0.0_f64; ng];
        let mut ap_w = vec![0.0_f64; grid.v22.slip_edges.len()];
        let mut rz: f64 = r_g.iter().zip(&z_g).map(|(a, b)| a * b).sum::<f64>()
            + r_w.iter().zip(&z_w).map(|(a, b)| a * b).sum::<f64>();

        let pcg_max = (ng + nw) * 2 + 32;
        for _ in 0..pcg_max {
            apply_v22_tangent_matvec(
                grid, cache, &zero_x, &zero_y, &zero_z, &zero_sp, &p_w, &p_g, 0.0,
                &mut fx, &mut fy, &mut fz, &mut fsp, &mut ap_g, &mut ap_w,
            );
            project_slip(&mut ap_w);
            let pap: f64 = p_g.iter().zip(&ap_g).map(|(a, b)| a * b).sum::<f64>()
                + p_w.iter().zip(&ap_w).map(|(a, b)| a * b).sum::<f64>();
            if !pap.is_finite() || pap <= 1.0e-300 {
                break;
            }
            let alpha = rz / pap;
            for i in 0..ng {
                sol_g[i] += alpha * p_g[i];
                r_g[i] -= alpha * ap_g[i];
            }
            if solve_slip {
                for i in 0..r_w.len() {
                    sol_w[i] += alpha * p_w[i];
                    r_w[i] -= alpha * ap_w[i];
                }
            }
            let r_nrm = (r_g.iter().map(|v| v * v).sum::<f64>() + r_w.iter().map(|v| v * v).sum::<f64>()).sqrt();
            if r_nrm <= 1.0e-13 * b_norm {
                break;
            }
            for i in 0..ng { z_g[i] = r_g[i] / dg_diag[i]; }
            if solve_slip {
                for i in 0..r_w.len() { z_w[i] = r_w[i] / dw_diag[i]; }
            }
            let rz_new: f64 = r_g.iter().zip(&z_g).map(|(a, b)| a * b).sum::<f64>()
                + r_w.iter().zip(&z_w).map(|(a, b)| a * b).sum::<f64>();
            if !rz_new.is_finite() || rz.abs() <= 1.0e-300 {
                break;
            }
            let beta = rz_new / rz;
            for i in 0..ng { p_g[i] = z_g[i] + beta * p_g[i]; }
            if solve_slip {
                for i in 0..r_w.len() { p_w[i] = z_w[i] + beta * p_w[i]; }
            }
            rz = rz_new;
        }

        // Apply Newton update with line search guarding J > 0.
        let orig_g = gl_ghost_g.to_vec();
        let orig_w = edge_slip_w.to_vec();
        let mut step = 1.0_f64;
        let mut accepted = false;
        for _ in 0..10 {
            for i in 0..ng { gl_ghost_g[i] = orig_g[i] + step * sol_g[i]; }
            if solve_slip {
                for i in 0..edge_slip_w.len() { edge_slip_w[i] = orig_w[i] + step * sol_w[i]; }
            }
            if let Ok(ev) = evaluate_v22_forces_and_residuals(
                grid, ux, uy, uz, u_split_plus, edge_slip_w, gl_ghost_g,
                vx_opt, mag_src, cell_drive_stress, dyn_ghost_tractions,
                load_scale, include_external_loads, cache,
                &mut fx, &mut fy, &mut fz, &mut fsp, &mut rg, &mut rw,
            ) {
                eval = ev;
                accepted = true;
                break;
            }
            step *= 0.5;
        }
        if !accepted {
            gl_ghost_g.copy_from_slice(&orig_g);
            edge_slip_w.copy_from_slice(&orig_w);
            return Err(EngineError::new(
                "green_lagrange_inverted_element: ghost boundary closure failed with J <= 0",
            ));
        }
        let step_norm = (sol_g.iter().map(|v| v * v).sum::<f64>()
            + sol_w.iter().map(|v| v * v).sum::<f64>())
        .sqrt();
        if step_norm <= 1.0e-14 {
            break;
        }
    }
    Ok(eval)
}

// ============================================================================
// Quasistatic Solver (Newton-Raphson over load_steps for GL / Exact PCG for Schoenberg)
// ============================================================================

#[allow(clippy::too_many_arguments)]
pub fn solve_v22_quasistatic(
    grid: &StaggeredVirieuxGrid,
    state: &mut StaggeredMechanicalState,
    mag_src: MechanicalMagneticSource<'_>,
    drives: &AcousticDriveEvaluator,
    t_s: f64,
    picard_tol: f64,
    scratch: &mut ForceEvalScratch,
) -> Result<QuasistaticSolveReport, EngineError> {
    let nc = grid.cell_count();
    let ng = grid.ghost_edges.len();
    state.v22.ensure_sizes(&grid.v22, ng);
    scratch.ensure_sizes(grid);
    drives.eval_stresses_and_tractions(
        t_s,
        nc,
        ng,
        &mut scratch.cell_drive_stress,
        &mut scratch.ghost_tractions,
    )?;
    let cell_drv_opt = (!scratch.cell_drive_stress.is_empty())
        .then_some(scratch.cell_drive_stress.as_slice());
    let dyn_tr_opt = drives.has_ghost_tractions.then_some(&scratch.ghost_tractions);

    // Collect dynamic acoustic face forces once at t_s.
    let mut dyn_fx = vec![0.0_f64; grid.n_fx];
    let mut dyn_fy = vec![0.0_f64; grid.n_fy];
    let mut dyn_fz = vec![0.0_f64; grid.n_fz];
    if drives.has_face_forces {
        drives.add_normal_face_forces(t_s, &mut dyn_fx, &mut dyn_fy, &mut dyn_fz)?;
    }

    let is_nl = grid.v22.has_green_lagrange;
    let load_steps = if is_nl {
        grid.v22.nonlinear_solver.load_steps.max(1) as usize
    } else {
        1usize
    };
    let max_newton = if is_nl {
        grid.v22.nonlinear_solver.newton_max_iterations.max(1) as usize
    } else {
        6usize
    };
    let newton_rtol = if is_nl {
        grid.v22.nonlinear_solver.newton_rtol
    } else {
        picard_tol.max(1.0e-12)
    };
    let area_min = if grid.layout == FdmMechanicalLayoutIR::PlaneStress2D {
        grid.cell_m[0] * grid.cell_m[1]
    } else {
        (grid.cell_m[0] * grid.cell_m[1])
            .min(grid.cell_m[1] * grid.cell_m[2])
            .min(grid.cell_m[2] * grid.cell_m[0])
    };
    let newton_atol = (if is_nl {
        grid.v22.nonlinear_solver.newton_atol
    } else {
        1.0e-15
    }) * area_min.min(1.0);

    let mut diag = V22PackedVec::zeros(grid);
    compute_v22_tangent_diagonal(
        grid,
        &mut diag.ux,
        &mut diag.uy,
        &mut diag.uz,
        &mut diag.usp,
        &mut diag.g,
        &mut diag.w,
    );

    // Start from zero state for clean load stepping when starting fresh (or keep valid warm-start).
    let mut cache = V22CellStateCache::default();
    let mut res = V22PackedVec::zeros(grid);
    let mut delta = V22PackedVec::zeros(grid);
    let n_tot_dof = grid.total_face_dofs() + grid.v22.split_faces.len() + ng + grid.v22.slip_edges.len();
    let pcg_max_iters = n_tot_dof * 6 + 512;

    // Check if current state is valid (J > 0); if starting fresh at t=0, ensure Dirichlet faces start at 0 before step 1.
    let mut prev_lambda = 0.0_f64;
    let mut total_newton_this_call = 0u32;
    let mut last_step_newton = 0u32;
    let mut last_rel_res = 0.0_f64;
    let mut last_abs_res = 0.0_f64;
    let mut last_rhs_norm = 0.0_f64;
    let mut rbm_dim = 0usize;

    // Reset state to zero before load stepping if any cell currently violates J > 0 or load_steps > 1.
    let initial_valid = evaluate_v22_forces_and_residuals(
        grid,
        &state.ux,
        &state.uy,
        &state.uz,
        &state.v22.u_split_plus,
        &state.v22.edge_slip_w,
        &state.v22.gl_ghost_g,
        None,
        mag_src,
        cell_drv_opt,
        dyn_tr_opt,
        0.0,
        false,
        &mut cache,
        &mut res.ux,
        &mut res.uy,
        &mut res.uz,
        &mut res.usp,
        &mut res.g,
        &mut res.w,
    )
    .is_ok();
    if !initial_valid || load_steps > 1 || !is_nl {
        state.ux.fill(0.0);
        state.uy.fill(0.0);
        state.uz.fill(0.0);
        state.v22.u_split_plus.fill(0.0);
        state.v22.edge_slip_w.fill(0.0);
        state.v22.gl_ghost_g.fill(0.0);
    }

    let apply_dirichlet_scaled = |grid: &StaggeredVirieuxGrid,
                                  ux: &mut [f64],
                                  uy: &mut [f64],
                                  uz: &mut [f64],
                                  scale: f64| {
        for (i, f) in grid.faces_x.iter().enumerate() {
            if f.active && f.is_dirichlet {
                ux[i] = scale * f.dirichlet_value;
            }
        }
        for (i, f) in grid.faces_y.iter().enumerate() {
            if f.active && f.is_dirichlet {
                uy[i] = scale * f.dirichlet_value;
            }
        }
        if grid.layout != FdmMechanicalLayoutIR::PlaneStress2D {
            for (i, f) in grid.faces_z.iter().enumerate() {
                if f.active && f.is_dirichlet {
                    uz[i] = scale * f.dirichlet_value;
                }
            }
        }
    };

    for step_idx in 1..=load_steps {
        let lam = (step_idx as f64) / (load_steps as f64);
        let dlam = lam - prev_lambda;

        // Tangent Dirichlet predictor step: lifts nonzero Dirichlet increment dlam * u_D smoothly
        // through the current valid state (J > 0) so even large compression never falsely inverts
        // boundary cells at iteration 0!
        let has_nonzero_dirichlet = grid.faces_x.iter().any(|f| f.active && f.is_dirichlet && f.dirichlet_value != 0.0)
            || grid.faces_y.iter().any(|f| f.active && f.is_dirichlet && f.dirichlet_value != 0.0)
            || grid.faces_z.iter().any(|f| f.active && f.is_dirichlet && f.dirichlet_value != 0.0)
            || grid.edges.iter().flatten().any(|e| e.u_dirichlet_p != 0.0 || e.u_dirichlet_q != 0.0);

        if has_nonzero_dirichlet && dlam != 0.0 {
            // Evaluate tangent at current valid state (prev_lambda), then lift dlam * u_D.
            let _ = evaluate_v22_forces_and_residuals(
                grid, &state.ux, &state.uy, &state.uz,
                &state.v22.u_split_plus, &state.v22.edge_slip_w, &state.v22.gl_ghost_g,
                None, mag_src, cell_drv_opt, dyn_tr_opt, prev_lambda, false, &mut cache,
                &mut res.ux, &mut res.uy, &mut res.uz, &mut res.usp, &mut res.g, &mut res.w,
            )?;
            let mut du_dir = V22PackedVec::zeros(grid);
            apply_dirichlet_scaled(grid, &mut du_dir.ux, &mut du_dir.uy, &mut du_dir.uz, dlam);
            // Compute exact lift RHS = -K_T * (du_dir, dlam) including tangential edge Dirichlet values!
            let mut rhs_lift = V22PackedVec::zeros(grid);
            apply_v22_tangent_matvec(
                grid, &cache, &du_dir.ux, &du_dir.uy, &du_dir.uz, &du_dir.usp, &du_dir.w, &du_dir.g, dlam,
                &mut rhs_lift.ux, &mut rhs_lift.uy, &mut rhs_lift.uz, &mut rhs_lift.usp, &mut rhs_lift.g, &mut rhs_lift.w,
            );
            rhs_lift.scale(-1.0);
            let rbm = build_v22_rbm_modes(grid, &cache, &state.ux, &state.uy, &state.uz);
            let _ = solve_v22_linear_system(
                grid,
                |p, ap| {
                    apply_v22_tangent_matvec(
                        grid, &cache, &p.ux, &p.uy, &p.uz, &p.usp, &p.w, &p.g, 0.0,
                        &mut ap.ux, &mut ap.uy, &mut ap.uz, &mut ap.usp, &mut ap.g, &mut ap.w,
                    );
                },
                &diag,
                &rbm,
                &rhs_lift,
                1.0e-12,
                pcg_max_iters,
                &mut delta,
            )?;
            apply_dirichlet_scaled(grid, &mut state.ux, &mut state.uy, &mut state.uz, lam);
            for i in 0..grid.n_fx { if grid.faces_x[i].active && !grid.faces_x[i].is_dirichlet { state.ux[i] += delta.ux[i]; } }
            for i in 0..grid.n_fy { if grid.faces_y[i].active && !grid.faces_y[i].is_dirichlet { state.uy[i] += delta.uy[i]; } }
            for i in 0..grid.n_fz { if grid.faces_z[i].active && !grid.faces_z[i].is_dirichlet { state.uz[i] += delta.uz[i]; } }
            for i in 0..state.v22.u_split_plus.len() { state.v22.u_split_plus[i] += delta.usp[i]; }
            for i in 0..state.v22.gl_ghost_g.len() { state.v22.gl_ghost_g[i] += delta.g[i]; }
            for i in 0..state.v22.edge_slip_w.len() { state.v22.edge_slip_w[i] += delta.w[i]; }
        } else {
            apply_dirichlet_scaled(grid, &mut state.ux, &mut state.uy, &mut state.uz, lam);
        }

        // Compute reference residual norm `rhs_norm` for relative convergence metric.
        let mut eval = evaluate_v22_forces_and_residuals(
            grid, &state.ux, &state.uy, &state.uz,
            &state.v22.u_split_plus, &state.v22.edge_slip_w, &state.v22.gl_ghost_g,
            None, mag_src, cell_drv_opt, dyn_tr_opt, lam, true, &mut cache,
            &mut res.ux, &mut res.uy, &mut res.uz, &mut res.usp, &mut res.g, &mut res.w,
        )?;
        // Note: `res.ux/y/z/usp` is `F_ext - dPsi/du` (+), whereas `res.g/w` is `dPsi/d(g,w) - F_ext` -> flip `g/w` to match `-dPi`!
        for v in &mut res.g { *v = -*v; }
        for v in &mut res.w { *v = -*v; }
        if drives.has_face_forces {
            for i in 0..grid.n_fx { if grid.faces_x[i].active && !grid.faces_x[i].is_dirichlet { res.ux[i] += lam * dyn_fx[i]; } }
            for i in 0..grid.n_fy { if grid.faces_y[i].active && !grid.faces_y[i].is_dirichlet { res.uy[i] += lam * dyn_fy[i]; } }
            for i in 0..grid.n_fz { if grid.faces_z[i].active && !grid.faces_z[i].is_dirichlet { res.uz[i] += lam * dyn_fz[i]; } }
        }

        let rbm = build_v22_rbm_modes(grid, &cache, &state.ux, &state.uy, &state.uz);
        rbm_dim = rbm.len();
        project_rbm(&rbm, &mut res);
        let init_res_norm = res.norm();
        // Also compute scale from reaction/stress forces so prescribed-displacement problems have a meaningful denominator.
        let mut stress_force_scale = 0.0_f64;
        for c in 0..nc {
            if grid.material_id_mask[c] != 0 {
                let p = &cache.p_mat[c];
                for i in 0..3 {
                    for j in 0..3 {
                        let a_f = grid.vc / grid.cell_m[j];
                        stress_force_scale += (a_f * p[i][j]).powi(2);
                    }
                }
            }
        }
        let rhs_scale = init_res_norm.max(stress_force_scale.sqrt()).max(1.0e-300);
        last_rhs_norm = rhs_scale;

        let mut converged = init_res_norm <= newton_atol
            || (init_res_norm / rhs_scale <= newton_rtol && (!is_nl || init_res_norm <= 1.0e-12 * rhs_scale));
        last_step_newton = 0;
        last_abs_res = init_res_norm;
        last_rel_res = init_res_norm / rhs_scale;

        for nit in 0..max_newton {
            if converged {
                break;
            }
            let rbm_iter = if is_nl && nit > 0 {
                build_v22_rbm_modes(grid, &cache, &state.ux, &state.uy, &state.uz)
            } else {
                rbm.clone()
            };
            let linear_rtol = (newton_rtol * 1.0e-3).clamp(1.0e-14, 1.0e-11);
            let (_pcg_it, _pcg_rel) = solve_v22_linear_system(
                grid,
                |p, ap| {
                    apply_v22_tangent_matvec(
                        grid, &cache, &p.ux, &p.uy, &p.uz, &p.usp, &p.w, &p.g, 0.0,
                        &mut ap.ux, &mut ap.uy, &mut ap.uz, &mut ap.usp, &mut ap.g, &mut ap.w,
                    );
                },
                &diag,
                &rbm_iter,
                &res,
                linear_rtol,
                pcg_max_iters,
                &mut delta,
            )?;

            // Backtracking line search enforcing J > 0 and residual reduction on nonlinear steps.
            let orig_ux = state.ux.clone();
            let orig_uy = state.uy.clone();
            let orig_uz = state.uz.clone();
            let orig_usp = state.v22.u_split_plus.clone();
            let orig_g = state.v22.gl_ghost_g.clone();
            let orig_w = state.v22.edge_slip_w.clone();

            let mut alpha = 1.0_f64;
            let mut accepted = false;
            let prev_res_norm = res.norm();
            for _ls in 0..16 {
                for i in 0..grid.n_fx {
                    state.ux[i] = if grid.faces_x[i].active && !grid.faces_x[i].is_dirichlet {
                        orig_ux[i] + alpha * delta.ux[i]
                    } else {
                        orig_ux[i]
                    };
                }
                for i in 0..grid.n_fy {
                    state.uy[i] = if grid.faces_y[i].active && !grid.faces_y[i].is_dirichlet {
                        orig_uy[i] + alpha * delta.uy[i]
                    } else {
                        orig_uy[i]
                    };
                }
                for i in 0..grid.n_fz {
                    state.uz[i] = if grid.faces_z[i].active && !grid.faces_z[i].is_dirichlet {
                        orig_uz[i] + alpha * delta.uz[i]
                    } else {
                        orig_uz[i]
                    };
                }
                for i in 0..orig_usp.len() { state.v22.u_split_plus[i] = orig_usp[i] + alpha * delta.usp[i]; }
                for i in 0..orig_g.len() { state.v22.gl_ghost_g[i] = orig_g[i] + alpha * delta.g[i]; }
                for i in 0..orig_w.len() { state.v22.edge_slip_w[i] = orig_w[i] + alpha * delta.w[i]; }

                match evaluate_v22_forces_and_residuals(
                    grid, &state.ux, &state.uy, &state.uz,
                    &state.v22.u_split_plus, &state.v22.edge_slip_w, &state.v22.gl_ghost_g,
                    None, mag_src, cell_drv_opt, dyn_tr_opt, lam, true, &mut cache,
                    &mut res.ux, &mut res.uy, &mut res.uz, &mut res.usp, &mut res.g, &mut res.w,
                ) {
                    Ok(ev) => {
                        for v in &mut res.g { *v = -*v; }
                        for v in &mut res.w { *v = -*v; }
                        if drives.has_face_forces {
                            for i in 0..grid.n_fx { if grid.faces_x[i].active && !grid.faces_x[i].is_dirichlet { res.ux[i] += lam * dyn_fx[i]; } }
                            for i in 0..grid.n_fy { if grid.faces_y[i].active && !grid.faces_y[i].is_dirichlet { res.uy[i] += lam * dyn_fy[i]; } }
                            for i in 0..grid.n_fz { if grid.faces_z[i].active && !grid.faces_z[i].is_dirichlet { res.uz[i] += lam * dyn_fz[i]; } }
                        }
                        project_rbm(&rbm_iter, &mut res);
                        let new_norm = res.norm();
                        if new_norm.is_finite()
                            && (new_norm <= prev_res_norm * (1.0 - 1.0e-4 * alpha)
                                || new_norm <= newton_atol
                                || new_norm / rhs_scale <= newton_rtol
                                || alpha <= 1.0 / 1024.0)
                        {
                            eval = ev;
                            accepted = true;
                            break;
                        }
                    }
                    Err(_) => {}
                }
                alpha *= 0.5;
            }
            if !accepted {
                state.ux = orig_ux;
                state.uy = orig_uy;
                state.uz = orig_uz;
                state.v22.u_split_plus = orig_usp;
                state.v22.gl_ghost_g = orig_g;
                state.v22.edge_slip_w = orig_w;
                return Err(EngineError::new(
                    "green_lagrange_newton_line_search_failed: could not find valid step with J > 0",
                ));
            }

            last_step_newton += 1;
            total_newton_this_call += 1;
            last_abs_res = res.norm();
            // Refresh stress_force_scale in case we started from u=0 with zero traction (pure Dirichlet).
            let mut cur_sf = 0.0_f64;
            for c in 0..nc {
                if grid.material_id_mask[c] != 0 {
                    let p = &cache.p_mat[c];
                    for i in 0..3 {
                        for j in 0..3 {
                            let a_f = grid.vc / grid.cell_m[j];
                            cur_sf += (a_f * p[i][j]).powi(2);
                        }
                    }
                }
            }
            let denom = rhs_scale.max(cur_sf.sqrt()).max(1.0e-300);
            last_rel_res = last_abs_res / denom;
            if last_abs_res <= newton_atol || last_rel_res <= newton_rtol {
                converged = true;
                break;
            }
        }

        if !converged {
            return Err(EngineError::new(format!(
                "green_lagrange_newton_nonconvergent: load step {step_idx}/{load_steps} failed to converge in {max_newton} iterations (rel_res={last_rel_res:.3e}, abs_res={last_abs_res:.3e})"
            )));
        }

        state.v22.last_interface_energy_j = eval.e_if;
        state.v22.min_deformation_jacobian = eval.min_jacobian;
        state.v22.max_green_lagrange_strain = eval.max_gl_strain;
        prev_lambda = lam;
    }

    state.vx.fill(0.0);
    state.vy.fill(0.0);
    state.vz.fill(0.0);
    state.v22.v_split_plus.fill(0.0);
    state.v22.edge_slip_w_dot.fill(0.0);
    state.v22.gl_ghost_g_dot.fill(0.0);
    state.v22.last_newton_iterations = last_step_newton;
    state.v22.total_newton_iterations = state
        .v22
        .total_newton_iterations
        .saturating_add(total_newton_this_call);
    state.v22.last_newton_rel_residual = last_rel_res;
    state.forces_valid = false;
    state.last_elastic_residual_norm = last_rel_res;

    Ok(QuasistaticSolveReport {
        iterations: total_newton_this_call as usize,
        rel_residual: last_rel_res,
        abs_residual: last_abs_res,
        rhs_norm: last_rhs_norm,
        rbm_nullspace_dim: rbm_dim,
        pin_dofs: Vec::new(),
    })
}

// ============================================================================
// Elastodynamics: Symplectic Velocity-Verlet & Nonlinear Implicit HHT-alpha
// ============================================================================

/// Backward Euler for tangential slip and its rate on a viscous edge.
/// The increment form avoids subtracting two nearly equal slips at small dt.
fn slip_increment(w: f64, traction: f64, stiffness: f64, viscosity: f64, dt: f64) -> Option<(f64, f64)> {
    if dt <= 0.0 || viscosity <= 0.0 {
        return None;
    }
    let rate = (traction - stiffness * w) / (viscosity + dt * stiffness);
    Some((w + dt * rate, rate))
}

#[allow(clippy::too_many_arguments)]
fn update_viscous_edge_slips(
    grid: &StaggeredVirieuxGrid,
    ux: &[f64],
    uy: &[f64],
    uz: &[f64],
    u_split_plus: &[f64],
    vx: &[f64],
    vy: &[f64],
    vz: &[f64],
    v_split_plus: &[f64],
    gl_ghost_g: &[f64],
    dt: f64,
    edge_slip_w: &mut [f64],
    edge_slip_w_dot: &mut [f64],
) {
    if dt <= 0.0 || !grid.v22.has_schoenberg || grid.v22.slip_edges.is_empty() {
        return;
    }
    let mut g1 = [Vec::new(), Vec::new(), Vec::new()];
    let mut g2 = [Vec::new(), Vec::new(), Vec::new()];
    let mut g1_dot = [Vec::new(), Vec::new(), Vec::new()];
    let mut g2_dot = [Vec::new(), Vec::new(), Vec::new()];
    let zero_w = vec![0.0_f64; grid.v22.slip_edges.len()];
    let zero_g = vec![0.0_f64; grid.ghost_edges.len()];
    compute_v22_edge_gradients(
        grid, ux, uy, uz, u_split_plus, &zero_w, gl_ghost_g, 1.0, true, false, &mut g1, &mut g2,
    );
    compute_v22_edge_gradients(
        grid, vx, vy, vz, v_split_plus, &zero_w, &zero_g, 0.0, true, false, &mut g1_dot, &mut g2_dot,
    );
    for (se_idx, se) in grid.v22.slip_edges.iter().enumerate() {
        let gamma_tot = g1[se.family][se.edge_idx] + g2[se.family][se.edge_idx];
        let gamma_dot = g1_dot[se.family][se.edge_idx] + g2_dot[se.family][se.edge_idx];
        let c_over_h = se.c_harm / se.h_axis;
        let eta_over_h = se.eta_harm / se.h_axis;
        let k_tot = se.k_slip + c_over_h;
        let d_tot = se.d_slip + eta_over_h;
        let traction = se.c_harm * gamma_tot + se.eta_harm * gamma_dot;
        if let Some((w, rate)) = slip_increment(edge_slip_w[se_idx], traction, k_tot, d_tot, dt) {
            edge_slip_w[se_idx] = w;
            edge_slip_w_dot[se_idx] = rate;
        }
    }
}

// Exact flow for two free, positive lumped masses. integrated_drag = dt * area * D_nn.
fn damp_split_pair(vm: f64, vp: f64, mm: f64, mp: f64, integrated_drag: f64) -> (f64, f64) {
    let exponent = -integrated_drag * (mm.recip() + mp.recip());
    let removed = -(vp - vm) * exponent.exp_m1();
    let mass = mm + mp;
    (vm + (mp / mass) * removed, vp - (mm / mass) * removed)
}

/// Apply the momentum-conserving normal dashpot flow
/// across all split Schoenberg normal faces `(v_minus, v_plus)`.
fn apply_schoenberg_normal_dashpot_kick(
    grid: &StaggeredVirieuxGrid,
    dt_kick: f64,
    vx: &mut [f64],
    vy: &mut [f64],
    vz: &mut [f64],
    v_split_plus: &mut [f64],
) {
    if !grid.v22.has_schoenberg || !grid.v22.has_interface_damping || dt_kick <= 0.0 {
        return;
    }
    for (sp, sf) in grid.v22.split_faces.iter().enumerate() {
        if sf.d_nn <= 0.0 || sf.mass_minus <= 0.0 || sf.mass_plus <= 0.0 {
            continue;
        }
        let vm = match sf.axis {
            0 => vx[sf.face_idx],
            1 => vy[sf.face_idx],
            2 => vz[sf.face_idx],
            _ => unreachable!(),
        };
        let (vm_new, vp_new) = damp_split_pair(
            vm, v_split_plus[sp], sf.mass_minus, sf.mass_plus, dt_kick * sf.area * sf.d_nn,
        );
        match sf.axis {
            0 => vx[sf.face_idx] = vm_new,
            1 => vy[sf.face_idx] = vm_new,
            2 => vz[sf.face_idx] = vm_new,
            _ => unreachable!(),
        }
        v_split_plus[sp] = vp_new;
    }
}

/// Evaluate dynamic forces (including drives, ABL/Rayleigh/LK damping, ghost/slip closure)
/// for Velocity-Verlet at time `t_s`.
#[allow(clippy::too_many_arguments)]
fn eval_v22_dynamic_forces(
    grid: &StaggeredVirieuxGrid,
    ux: &[f64],
    uy: &[f64],
    uz: &[f64],
    u_split_plus: &[f64],
    vx: &[f64],
    vy: &[f64],
    vz: &[f64],
    v_split_plus: &[f64],
    edge_slip_w: &mut [f64],
    edge_slip_w_dot: &mut [f64],
    gl_ghost_g: &mut [f64],
    gl_ghost_g_dot: &[f64],
    mag_src: MechanicalMagneticSource<'_>,
    drives: &AcousticDriveEvaluator,
    t_s: f64,
    dt_step: f64,
    scratch: &mut ForceEvalScratch,
    cache: &mut V22CellStateCache,
    fx_out: &mut [f64],
    fy_out: &mut [f64],
    fz_out: &mut [f64],
    f_split_out: &mut [f64],
) -> Result<V22EvalResult, EngineError> {
    let nc = grid.cell_count();
    let ng = grid.ghost_edges.len();
    scratch.ensure_sizes(grid);
    drives.eval_stresses_and_tractions(
        t_s,
        nc,
        ng,
        &mut scratch.cell_drive_stress,
        &mut scratch.ghost_tractions,
    )?;
    let cell_drv_opt = (!scratch.cell_drive_stress.is_empty())
        .then_some(scratch.cell_drive_stress.as_slice());
    let dyn_tr_opt = drives.has_ghost_tractions.then_some(&scratch.ghost_tractions);

    let has_visc_slip = grid.v22.has_schoenberg
        && grid.v22.slip_edges.iter().any(SchoenbergEdgeSlip::has_viscous_memory);
    if has_visc_slip {
        update_viscous_edge_slips(
            grid, ux, uy, uz, u_split_plus, vx, vy, vz, v_split_plus, gl_ghost_g,
            dt_step, edge_slip_w, edge_slip_w_dot,
        );
    }

    // Solve ghost closure (and lossless tangential slips if not updated by viscous ODE).
    let _ = solve_v22_auxiliary_closure(
        grid, ux, uy, uz, u_split_plus,
        if grid.has_any_viscosity {
            Some((vx, vy, vz, v_split_plus, edge_slip_w_dot, gl_ghost_g_dot))
        } else {
            None
        },
        mag_src, cell_drv_opt, dyn_tr_opt, 1.0, true, !has_visc_slip,
        edge_slip_w, gl_ghost_g, cache,
    )?;

    let mut rg = vec![0.0_f64; ng];
    let mut rw = vec![0.0_f64; grid.v22.slip_edges.len()];
    // The normal dashpot is integrated separately on both sides of the Verlet update.
    let eval = evaluate_v22_forces_and_residuals(
        grid, ux, uy, uz, u_split_plus, edge_slip_w, gl_ghost_g,
        if grid.has_any_viscosity {
            Some((vx, vy, vz, v_split_plus, edge_slip_w_dot, gl_ghost_g_dot))
        } else {
            None
        },
        mag_src, cell_drv_opt, dyn_tr_opt, 1.0, true, cache,
        fx_out, fy_out, fz_out, f_split_out, &mut rg, &mut rw,
    )?;
    // Subtract normal dashpot that evaluate_v22_forces added if grid.has_any_viscosity was true,
    // so we don't double-count with apply_schoenberg_normal_dashpot_kick.
    if grid.has_any_viscosity && grid.v22.has_schoenberg && grid.v22.has_interface_damping {
        for (sp, sf) in grid.v22.split_faces.iter().enumerate() {
            if sf.d_nn > 0.0 {
                let vm = match sf.axis {
                    0 => vx[sf.face_idx],
                    1 => vy[sf.face_idx],
                    2 => vz[sf.face_idx],
                    _ => unreachable!(),
                };
                let fd = sf.area * sf.d_nn * (v_split_plus[sp] - vm);
                match sf.axis {
                    0 => fx_out[sf.face_idx] -= fd,
                    1 => fy_out[sf.face_idx] -= fd,
                    2 => fz_out[sf.face_idx] -= fd,
                    _ => unreachable!(),
                }
                f_split_out[sp] += fd;
            }
        }
    }

    if drives.has_face_forces {
        drives.add_normal_face_forces(t_s, fx_out, fy_out, fz_out)?;
    }
    Ok(eval)
}

/// Velocity-Verlet for finite strain and split faces with symmetric normal damping.
#[allow(clippy::too_many_arguments)]
pub fn step_v22_verlet_substep(
    grid: &StaggeredVirieuxGrid,
    state: &mut StaggeredMechanicalState,
    src0: MechanicalMagneticSource<'_>,
    src1: MechanicalMagneticSource<'_>,
    abl: &PerObjectAblDamping,
    _pml: &AdeCfsPmlEngine,
    drives: &AcousticDriveEvaluator,
    thermal: &ThermalMechanicalBath,
    t_start: f64,
    dt_sub: f64,
    step_id: u64,
    scratch: &mut ForceEvalScratch,
) -> Result<(), EngineError> {
    let ng = grid.ghost_edges.len();
    state.v22.ensure_sizes(&grid.v22, ng);
    let mut cache = V22CellStateCache::default();

    // Strang split: D(h/2) surrounds the complete kick-drift-kick, not just the drift.
    let half_dt = 0.5 * dt_sub;
    apply_schoenberg_normal_dashpot_kick(
        grid, half_dt, &mut state.vx, &mut state.vy, &mut state.vz, &mut state.v22.v_split_plus,
    );
    // A Kelvin-Voigt force evaluated at a previous velocity is no longer current.
    if !state.forces_valid || (grid.has_any_viscosity && grid.v22.has_schoenberg) {
        let ev0 = eval_v22_dynamic_forces(
            grid,
            &state.ux, &state.uy, &state.uz, &state.v22.u_split_plus,
            &state.vx, &state.vy, &state.vz, &state.v22.v_split_plus,
            &mut state.v22.edge_slip_w, &mut state.v22.edge_slip_w_dot,
            &mut state.v22.gl_ghost_g, &state.v22.gl_ghost_g_dot,
            src0, drives, t_start, 0.0, scratch, &mut cache,
            &mut state.fx_cache, &mut state.fy_cache, &mut state.fz_cache,
            &mut state.v22.f_split_plus_cache,
        )?;
        state.v22.last_interface_energy_j = ev0.e_if;
        state.v22.min_deformation_jacobian = ev0.min_jacobian;
        state.v22.max_green_lagrange_strain = ev0.max_gl_strain;
        state.forces_valid = true;
    }

    let is_ps2d = grid.layout == FdmMechanicalLayoutIR::PlaneStress2D;

    let kick_axis = |faces: &[super::staggered_grid::FaceDofInfo],
                     abl_arr: &[f64],
                     f_arr: &[f64],
                     v_arr: &mut [f64],
                     axis_id: u64,
                     half_kick_id: u64| {
        for (i, f) in faces.iter().enumerate() {
            if !f.active || f.is_dirichlet || f.mass <= 0.0 {
                v_arr[i] = 0.0;
                continue;
            }
            let damp = f.rayleigh_damping + abl_arr[i] + f.impedance_normal / f.mass;
            let therm = if thermal.enabled && f.thermal_mass_damping > 0.0 {
                thermal.half_kick_velocity_impulse(
                    f.thermal_mass_damping, f.mass, dt_sub, step_id, half_kick_id, (axis_id << 40) | (i as u64),
                )
            } else {
                0.0
            };
            let c_half = 0.5 * half_dt * damp;
            let v_new = ((1.0 - c_half) * v_arr[i] + half_dt * (f_arr[i] / f.mass) + therm)
                / (1.0 + c_half);
            v_arr[i] = v_new;
        }
    };

    // Kick 1 (half-step)
    kick_axis(&grid.faces_x, &abl.face_x, &state.fx_cache, &mut state.vx, 0, 0);
    kick_axis(&grid.faces_y, &abl.face_y, &state.fy_cache, &mut state.vy, 1, 0);
    if !is_ps2d {
        kick_axis(&grid.faces_z, &abl.face_z, &state.fz_cache, &mut state.vz, 2, 0);
    }
    for (sp, sf) in grid.v22.split_faces.iter().enumerate() {
        if sf.mass_plus <= 0.0 {
            continue;
        }
        let abl_p = match sf.axis {
            0 => abl.face_x[sf.face_idx],
            1 => abl.face_y[sf.face_idx],
            2 => abl.face_z[sf.face_idx],
            _ => 0.0,
        };
        let damp = sf.rayleigh_plus + abl_p;
        let c_half = 0.5 * half_dt * damp;
        state.v22.v_split_plus[sp] =
            ((1.0 - c_half) * state.v22.v_split_plus[sp]
                + half_dt * (state.v22.f_split_plus_cache[sp] / sf.mass_plus))
                / (1.0 + c_half);
    }

    // Drift (full step)
    for (i, f) in grid.faces_x.iter().enumerate() {
        if f.active && !f.is_dirichlet { state.ux[i] += dt_sub * state.vx[i]; }
    }
    for (i, f) in grid.faces_y.iter().enumerate() {
        if f.active && !f.is_dirichlet { state.uy[i] += dt_sub * state.vy[i]; }
    }
    if !is_ps2d {
        for (i, f) in grid.faces_z.iter().enumerate() {
            if f.active && !f.is_dirichlet { state.uz[i] += dt_sub * state.vz[i]; }
        }
    }
    for sp in 0..state.v22.u_split_plus.len() {
        state.v22.u_split_plus[sp] += dt_sub * state.v22.v_split_plus[sp];
    }

    // Evaluate forces at t + dt_sub (checking J > 0 on every cell!)
    let ev1 = eval_v22_dynamic_forces(
        grid,
        &state.ux, &state.uy, &state.uz, &state.v22.u_split_plus,
        &state.vx, &state.vy, &state.vz, &state.v22.v_split_plus,
        &mut state.v22.edge_slip_w, &mut state.v22.edge_slip_w_dot,
        &mut state.v22.gl_ghost_g, &state.v22.gl_ghost_g_dot,
        src1, drives, t_start + dt_sub, dt_sub, scratch, &mut cache,
        &mut state.fx_cache, &mut state.fy_cache, &mut state.fz_cache,
        &mut state.v22.f_split_plus_cache,
    )?;

    // Kick 2 (half-step)
    kick_axis(&grid.faces_x, &abl.face_x, &state.fx_cache, &mut state.vx, 0, 1);
    kick_axis(&grid.faces_y, &abl.face_y, &state.fy_cache, &mut state.vy, 1, 1);
    if !is_ps2d {
        kick_axis(&grid.faces_z, &abl.face_z, &state.fz_cache, &mut state.vz, 2, 1);
    }
    for (sp, sf) in grid.v22.split_faces.iter().enumerate() {
        if sf.mass_plus <= 0.0 {
            continue;
        }
        let abl_p = match sf.axis {
            0 => abl.face_x[sf.face_idx],
            1 => abl.face_y[sf.face_idx],
            2 => abl.face_z[sf.face_idx],
            _ => 0.0,
        };
        let damp = sf.rayleigh_plus + abl_p;
        let c_half = 0.5 * half_dt * damp;
        state.v22.v_split_plus[sp] =
            ((1.0 - c_half) * state.v22.v_split_plus[sp]
                + half_dt * (state.v22.f_split_plus_cache[sp] / sf.mass_plus))
                / (1.0 + c_half);
    }
    apply_schoenberg_normal_dashpot_kick(
        grid, half_dt, &mut state.vx, &mut state.vy, &mut state.vz, &mut state.v22.v_split_plus,
    );

    state.v22.last_interface_energy_j = ev1.e_if;
    state.v22.min_deformation_jacobian = ev1.min_jacobian;
    state.v22.max_green_lagrange_strain = ev1.max_gl_strain;
    state.forces_valid = true;
    Ok(())
}

/// Nonlinear Total-Lagrangian Implicit HHT-alpha substep with Newton-Raphson corrector
/// supporting Green-Lagrange finite strain AND Schoenberg linear-slip interfaces.
#[allow(clippy::too_many_arguments)]
pub fn step_v22_implicit_hht(
    grid: &StaggeredVirieuxGrid,
    alpha_hht: f64,
    state: &mut StaggeredMechanicalState,
    src0: MechanicalMagneticSource<'_>,
    src1: MechanicalMagneticSource<'_>,
    abl: &PerObjectAblDamping,
    drives: &AcousticDriveEvaluator,
    t_start: f64,
    dt_sub: f64,
    scratch: &mut ForceEvalScratch,
) -> Result<(), EngineError> {
    let ng = grid.ghost_edges.len();
    state.v22.ensure_sizes(&grid.v22, ng);
    let alpha = alpha_hht.clamp(-1.0 / 3.0, 0.0);
    let gamma = 0.5 - alpha;
    let beta = 0.25 * (1.0 - alpha) * (1.0 - alpha);
    let c0 = 1.0 / (beta * dt_sub * dt_sub);
    let c1 = gamma / (beta * dt_sub);
    let is_ps2d = grid.layout == FdmMechanicalLayoutIR::PlaneStress2D;

    let nc = grid.cell_count();
    let vx_n = state.vx.clone();
    let vy_n = state.vy.clone();
    let vz_n = state.vz.clone();
    let vsp_n = state.v22.v_split_plus.clone();
    let w_n = state.v22.edge_slip_w.clone();
    let w_dot_n = state.v22.edge_slip_w_dot.clone();
    let g_dot_n = state.v22.gl_ghost_g_dot.clone();

    scratch.ensure_sizes(grid);
    drives.eval_stresses_and_tractions(
        t_start, nc, ng, &mut scratch.cell_drive_stress, &mut scratch.ghost_tractions,
    )?;
    let cell_drv0_opt = (!scratch.cell_drive_stress.is_empty()).then_some(scratch.cell_drive_stress.as_slice());
    let dyn_tr0_opt = drives.has_ghost_tractions.then_some(&scratch.ghost_tractions);
    let mut cache0 = V22CellStateCache::default();
    if !state.hht_state.initialized {
        let solve_slip0 = !grid.v22.slip_edges.iter().any(SchoenbergEdgeSlip::has_viscous_memory);
        let _ = solve_v22_auxiliary_closure(
            grid, &state.ux, &state.uy, &state.uz, &state.v22.u_split_plus,
            Some((&vx_n, &vy_n, &vz_n, &vsp_n, &w_dot_n, &g_dot_n)),
            src0, cell_drv0_opt, dyn_tr0_opt, 1.0, true, solve_slip0,
            &mut state.v22.edge_slip_w, &mut state.v22.gl_ghost_g, &mut cache0,
        )?;
    }
    let mut f0x = vec![0.0_f64; grid.n_fx];
    let mut f0y = vec![0.0_f64; grid.n_fy];
    let mut f0z = vec![0.0_f64; grid.n_fz];
    let mut f0sp = vec![0.0_f64; grid.v22.split_faces.len()];
    let mut rg0 = vec![0.0_f64; ng];
    let mut rw0 = vec![0.0_f64; grid.v22.slip_edges.len()];
    let _ = evaluate_v22_forces_and_residuals(
        grid, &state.ux, &state.uy, &state.uz, &state.v22.u_split_plus,
        &state.v22.edge_slip_w, &state.v22.gl_ghost_g,
        Some((&vx_n, &vy_n, &vz_n, &vsp_n, &w_dot_n, &g_dot_n)),
        src0, cell_drv0_opt, dyn_tr0_opt, 1.0, true, &mut cache0,
        &mut f0x, &mut f0y, &mut f0z, &mut f0sp, &mut rg0, &mut rw0,
    )?;
    if drives.has_face_forces {
        drives.add_normal_face_forces(t_start, &mut f0x, &mut f0y, &mut f0z)?;
    }

    // Initialize acceleration a^0 = M^{-1} (F^0 - D v^0) if needed.
    if !state.hht_state.initialized {
        state.hht_state.ax.resize(grid.n_fx, 0.0);
        state.hht_state.ay.resize(grid.n_fy, 0.0);
        state.hht_state.az.resize(grid.n_fz, 0.0);
        for (i, f) in grid.faces_x.iter().enumerate() {
            if f.active && !f.is_dirichlet && f.mass > 0.0 {
                let d = f.mass * (f.rayleigh_damping + abl.face_x[i]) + f.impedance_normal;
                state.hht_state.ax[i] = (f0x[i] - d * vx_n[i]) / f.mass;
            }
        }
        for (i, f) in grid.faces_y.iter().enumerate() {
            if f.active && !f.is_dirichlet && f.mass > 0.0 {
                let d = f.mass * (f.rayleigh_damping + abl.face_y[i]) + f.impedance_normal;
                state.hht_state.ay[i] = (f0y[i] - d * vy_n[i]) / f.mass;
            }
        }
        if !is_ps2d {
            for (i, f) in grid.faces_z.iter().enumerate() {
                if f.active && !f.is_dirichlet && f.mass > 0.0 {
                    let d = f.mass * (f.rayleigh_damping + abl.face_z[i]) + f.impedance_normal;
                    state.hht_state.az[i] = (f0z[i] - d * vz_n[i]) / f.mass;
                }
            }
        }
        for (sp, sf) in grid.v22.split_faces.iter().enumerate() {
            if sf.mass_plus > 0.0 {
                let abl_p = match sf.axis {
                    0 => abl.face_x[sf.face_idx],
                    1 => abl.face_y[sf.face_idx],
                    2 => abl.face_z[sf.face_idx],
                    _ => 0.0,
                };
                let d = sf.mass_plus * (sf.rayleigh_plus + abl_p);
                state.v22.hht_a_split_plus[sp] = (f0sp[sp] - d * vsp_n[sp]) / sf.mass_plus;
            }
        }
        state.hht_state.initialized = true;
    }

    // Newmark predictors.
    let mut ux_p = vec![0.0_f64; grid.n_fx];
    let mut uy_p = vec![0.0_f64; grid.n_fy];
    let mut uz_p = vec![0.0_f64; grid.n_fz];
    let mut usp_p = vec![0.0_f64; grid.v22.split_faces.len()];
    let mut vx_p = vec![0.0_f64; grid.n_fx];
    let mut vy_p = vec![0.0_f64; grid.n_fy];
    let mut vz_p = vec![0.0_f64; grid.n_fz];
    let mut vsp_p = vec![0.0_f64; grid.v22.split_faces.len()];

    let dt2_c = dt_sub * dt_sub * (0.5 - beta);
    let dt_g = dt_sub * (1.0 - gamma);
    for (i, f) in grid.faces_x.iter().enumerate() {
        if f.active && !f.is_dirichlet {
            ux_p[i] = state.ux[i] + dt_sub * state.vx[i] + dt2_c * state.hht_state.ax[i];
            vx_p[i] = state.vx[i] + dt_g * state.hht_state.ax[i];
            state.ux[i] = ux_p[i];
            state.vx[i] = vx_p[i];
        }
    }
    for (i, f) in grid.faces_y.iter().enumerate() {
        if f.active && !f.is_dirichlet {
            uy_p[i] = state.uy[i] + dt_sub * state.vy[i] + dt2_c * state.hht_state.ay[i];
            vy_p[i] = state.vy[i] + dt_g * state.hht_state.ay[i];
            state.uy[i] = uy_p[i];
            state.vy[i] = vy_p[i];
        }
    }
    if !is_ps2d {
        for (i, f) in grid.faces_z.iter().enumerate() {
            if f.active && !f.is_dirichlet {
                uz_p[i] = state.uz[i] + dt_sub * state.vz[i] + dt2_c * state.hht_state.az[i];
                vz_p[i] = state.vz[i] + dt_g * state.hht_state.az[i];
                state.uz[i] = uz_p[i];
                state.vz[i] = vz_p[i];
            }
        }
    }
    for sp in 0..usp_p.len() {
        usp_p[sp] = state.v22.u_split_plus[sp] + dt_sub * state.v22.v_split_plus[sp] + dt2_c * state.v22.hht_a_split_plus[sp];
        vsp_p[sp] = state.v22.v_split_plus[sp] + dt_g * state.v22.hht_a_split_plus[sp];
        state.v22.u_split_plus[sp] = usp_p[sp];
        state.v22.v_split_plus[sp] = vsp_p[sp];
    }

    let one_p_a = 1.0 + alpha;
    drives.eval_stresses_and_tractions(
        t_start + dt_sub, nc, ng, &mut scratch.cell_drive_stress, &mut scratch.ghost_tractions,
    )?;
    let cell_drv_opt = (!scratch.cell_drive_stress.is_empty()).then_some(scratch.cell_drive_stress.as_slice());
    let dyn_tr_opt = drives.has_ghost_tractions.then_some(&scratch.ghost_tractions);
    let mut dyn_fx = vec![0.0_f64; grid.n_fx];
    let mut dyn_fy = vec![0.0_f64; grid.n_fy];
    let mut dyn_fz = vec![0.0_f64; grid.n_fz];
    if drives.has_face_forces {
        drives.add_normal_face_forces(t_start + dt_sub, &mut dyn_fx, &mut dyn_fy, &mut dyn_fz)?;
    }

    let mut diag = V22PackedVec::zeros(grid);
    compute_v22_tangent_diagonal(
        grid, &mut diag.ux, &mut diag.uy, &mut diag.uz, &mut diag.usp, &mut diag.g, &mut diag.w,
    );
    for i in 0..grid.n_fx {
        let f = &grid.faces_x[i];
        let d = f.mass * (f.rayleigh_damping + abl.face_x[i]) + f.impedance_normal;
        diag.ux[i] = c0 * f.mass + one_p_a * (c1 * d + diag.ux[i]);
    }
    for i in 0..grid.n_fy {
        let f = &grid.faces_y[i];
        let d = f.mass * (f.rayleigh_damping + abl.face_y[i]) + f.impedance_normal;
        diag.uy[i] = c0 * f.mass + one_p_a * (c1 * d + diag.uy[i]);
    }
    for i in 0..grid.n_fz {
        let f = &grid.faces_z[i];
        let d = f.mass * (f.rayleigh_damping + abl.face_z[i]) + f.impedance_normal;
        diag.uz[i] = c0 * f.mass + one_p_a * (c1 * d + diag.uz[i]);
    }
    for (sp, sf) in grid.v22.split_faces.iter().enumerate() {
        let abl_p = match sf.axis {
            0 => abl.face_x[sf.face_idx],
            1 => abl.face_y[sf.face_idx],
            2 => abl.face_z[sf.face_idx],
            _ => 0.0,
        };
        let d = sf.mass_plus * (sf.rayleigh_plus + abl_p) + sf.area * sf.d_nn;
        diag.usp[sp] = c0 * sf.mass_plus + one_p_a * (c1 * d + diag.usp[sp]);
    }
    for v in &mut diag.g { *v *= one_p_a; }
    let inv_dt_slip = if dt_sub > 0.0 { 1.0 / dt_sub } else { 0.0 };
    for (se_idx, se) in grid.v22.slip_edges.iter().enumerate() {
        diag.w[se_idx] = one_p_a * (diag.w[se_idx] + inv_dt_slip * se.area_e * se.d_slip);
    }

    let mut cache1 = V22CellStateCache::default();
    let mut res = V22PackedVec::zeros(grid);
    let mut delta = V22PackedVec::zeros(grid);
    let max_newton = if grid.v22.has_green_lagrange {
        grid.v22.nonlinear_solver.newton_max_iterations.max(1) as usize
    } else {
        2usize
    };
    let rtol = if grid.v22.has_green_lagrange {
        grid.v22.nonlinear_solver.newton_rtol
    } else {
        1.0e-11
    };
    let area_min = if grid.layout == FdmMechanicalLayoutIR::PlaneStress2D {
        grid.cell_m[0] * grid.cell_m[1]
    } else {
        (grid.cell_m[0] * grid.cell_m[1])
            .min(grid.cell_m[1] * grid.cell_m[2])
            .min(grid.cell_m[2] * grid.cell_m[0])
    };
    let atol_eff = grid.v22.nonlinear_solver.newton_atol * area_min.min(1.0);
    let n_tot = grid.total_face_dofs() + usp_p.len() + ng + grid.v22.slip_edges.len();
    let pcg_max = n_tot * 4 + 256;
    let empty_rbm: Vec<V22PackedVec> = Vec::new();
    let mut last_ev = V22EvalResult::default();
    let mut init_norm = 0.0_f64;

    for nit in 0..max_newton {
        // Compute current v^{n+1} and a^{n+1} from u^{n+1}
        for i in 0..grid.n_fx {
            if grid.faces_x[i].active && !grid.faces_x[i].is_dirichlet {
                state.vx[i] = vx_p[i] + c1 * (state.ux[i] - ux_p[i]);
            }
        }
        for i in 0..grid.n_fy {
            if grid.faces_y[i].active && !grid.faces_y[i].is_dirichlet {
                state.vy[i] = vy_p[i] + c1 * (state.uy[i] - uy_p[i]);
            }
        }
        if !is_ps2d {
            for i in 0..grid.n_fz {
                if grid.faces_z[i].active && !grid.faces_z[i].is_dirichlet {
                    state.vz[i] = vz_p[i] + c1 * (state.uz[i] - uz_p[i]);
                }
            }
        }
        for sp in 0..usp_p.len() {
            state.v22.v_split_plus[sp] = vsp_p[sp] + c1 * (state.v22.u_split_plus[sp] - usp_p[sp]);
        }
        for se_idx in 0..w_n.len() {
            state.v22.edge_slip_w_dot[se_idx] = (state.v22.edge_slip_w[se_idx] - w_n[se_idx]) * inv_dt_slip;
        }

        let mut f1 = V22PackedVec::zeros(grid);
        last_ev = evaluate_v22_forces_and_residuals(
            grid, &state.ux, &state.uy, &state.uz,
            &state.v22.u_split_plus, &state.v22.edge_slip_w, &state.v22.gl_ghost_g,
            Some((
                &state.vx, &state.vy, &state.vz, &state.v22.v_split_plus,
                &state.v22.edge_slip_w_dot, &state.v22.gl_ghost_g_dot,
            )),
            src1, cell_drv_opt, dyn_tr_opt, 1.0, true, &mut cache1,
            &mut f1.ux, &mut f1.uy, &mut f1.uz, &mut f1.usp, &mut f1.g, &mut f1.w,
        )?;
        if drives.has_face_forces {
            for i in 0..grid.n_fx { if grid.faces_x[i].active && !grid.faces_x[i].is_dirichlet { f1.ux[i] += dyn_fx[i]; } }
            for i in 0..grid.n_fy { if grid.faces_y[i].active && !grid.faces_y[i].is_dirichlet { f1.uy[i] += dyn_fy[i]; } }
            for i in 0..grid.n_fz { if grid.faces_z[i].active && !grid.faces_z[i].is_dirichlet { f1.uz[i] += dyn_fz[i]; } }
        }

        // HHT residual RHS = -(M a^{n+1} + (1+alpha)(D v^{n+1} - F^{n+1}) - alpha (D v^n - F^n))
        for i in 0..grid.n_fx {
            let f = &grid.faces_x[i];
            if f.active && !f.is_dirichlet {
                let d = f.mass * (f.rayleigh_damping + abl.face_x[i]) + f.impedance_normal;
                let a1 = c0 * (state.ux[i] - ux_p[i]);
                res.ux[i] = -(f.mass * a1 + one_p_a * (d * state.vx[i] - f1.ux[i]) - alpha * (d * vx_n[i] - f0x[i]));
            } else {
                res.ux[i] = 0.0;
            }
        }
        for i in 0..grid.n_fy {
            let f = &grid.faces_y[i];
            if f.active && !f.is_dirichlet {
                let d = f.mass * (f.rayleigh_damping + abl.face_y[i]) + f.impedance_normal;
                let a1 = c0 * (state.uy[i] - uy_p[i]);
                res.uy[i] = -(f.mass * a1 + one_p_a * (d * state.vy[i] - f1.uy[i]) - alpha * (d * vy_n[i] - f0y[i]));
            } else {
                res.uy[i] = 0.0;
            }
        }
        if !is_ps2d {
            for i in 0..grid.n_fz {
                let f = &grid.faces_z[i];
                if f.active && !f.is_dirichlet {
                    let d = f.mass * (f.rayleigh_damping + abl.face_z[i]) + f.impedance_normal;
                    let a1 = c0 * (state.uz[i] - uz_p[i]);
                    res.uz[i] = -(f.mass * a1 + one_p_a * (d * state.vz[i] - f1.uz[i]) - alpha * (d * vz_n[i] - f0z[i]));
                } else {
                    res.uz[i] = 0.0;
                }
            }
        }
        for (sp, sf) in grid.v22.split_faces.iter().enumerate() {
            let abl_p = match sf.axis {
                0 => abl.face_x[sf.face_idx],
                1 => abl.face_y[sf.face_idx],
                2 => abl.face_z[sf.face_idx],
                _ => 0.0,
            };
            let d = sf.mass_plus * (sf.rayleigh_plus + abl_p);
            let a1 = c0 * (state.v22.u_split_plus[sp] - usp_p[sp]);
            res.usp[sp] = -(sf.mass_plus * a1 + one_p_a * (d * state.v22.v_split_plus[sp] - f1.usp[sp]) - alpha * (d * vsp_n[sp] - f0sp[sp]));
        }
        for i in 0..ng { res.g[i] = -one_p_a * f1.g[i]; }
        for i in 0..f1.w.len() { res.w[i] = -one_p_a * f1.w[i]; }

        let rn = res.norm();
        if nit == 0 {
            init_norm = rn.max(1.0e-300);
        }
        if rn <= atol_eff || rn / init_norm <= rtol {
            break;
        }

        let _ = solve_v22_linear_system(
            grid,
            |p, ap| {
                apply_v22_tangent_matvec(
                    grid, &cache1, &p.ux, &p.uy, &p.uz, &p.usp, &p.w, &p.g, 0.0,
                    &mut ap.ux, &mut ap.uy, &mut ap.uz, &mut ap.usp, &mut ap.g, &mut ap.w,
                );
                ap.scale(one_p_a);
                for i in 0..grid.n_fx {
                    let f = &grid.faces_x[i];
                    if f.active && !f.is_dirichlet {
                        let d = f.mass * (f.rayleigh_damping + abl.face_x[i]) + f.impedance_normal;
                        ap.ux[i] += (c0 * f.mass + one_p_a * c1 * d) * p.ux[i];
                    }
                }
                for i in 0..grid.n_fy {
                    let f = &grid.faces_y[i];
                    if f.active && !f.is_dirichlet {
                        let d = f.mass * (f.rayleigh_damping + abl.face_y[i]) + f.impedance_normal;
                        ap.uy[i] += (c0 * f.mass + one_p_a * c1 * d) * p.uy[i];
                    }
                }
                if !is_ps2d {
                    for i in 0..grid.n_fz {
                        let f = &grid.faces_z[i];
                        if f.active && !f.is_dirichlet {
                            let d = f.mass * (f.rayleigh_damping + abl.face_z[i]) + f.impedance_normal;
                            ap.uz[i] += (c0 * f.mass + one_p_a * c1 * d) * p.uz[i];
                        }
                    }
                }
                for (sp, sf) in grid.v22.split_faces.iter().enumerate() {
                    let abl_p = match sf.axis {
                        0 => abl.face_x[sf.face_idx],
                        1 => abl.face_y[sf.face_idx],
                        2 => abl.face_z[sf.face_idx],
                        _ => 0.0,
                    };
                    let d = sf.mass_plus * (sf.rayleigh_plus + abl_p);
                    ap.usp[sp] += (c0 * sf.mass_plus + one_p_a * c1 * d) * p.usp[sp];
                    if sf.d_nn > 0.0 {
                        let dm = match sf.axis {
                            0 => p.ux[sf.face_idx],
                            1 => p.uy[sf.face_idx],
                            2 => p.uz[sf.face_idx],
                            _ => 0.0,
                        };
                        let fd = one_p_a * c1 * sf.area * sf.d_nn * (p.usp[sp] - dm);
                        match sf.axis {
                            0 => ap.ux[sf.face_idx] -= fd,
                            1 => ap.uy[sf.face_idx] -= fd,
                            2 => ap.uz[sf.face_idx] -= fd,
                            _ => {}
                        }
                        ap.usp[sp] += fd;
                    }
                }
                for (se_idx, se) in grid.v22.slip_edges.iter().enumerate() {
                    if se.d_slip > 0.0 {
                        ap.w[se_idx] += one_p_a * inv_dt_slip * se.area_e * se.d_slip * p.w[se_idx];
                    }
                }
            },
            &diag,
            &empty_rbm,
            &res,
            1.0e-12,
            pcg_max,
            &mut delta,
        )?;

        for i in 0..grid.n_fx { if grid.faces_x[i].active && !grid.faces_x[i].is_dirichlet { state.ux[i] += delta.ux[i]; } }
        for i in 0..grid.n_fy { if grid.faces_y[i].active && !grid.faces_y[i].is_dirichlet { state.uy[i] += delta.uy[i]; } }
        if !is_ps2d {
            for i in 0..grid.n_fz { if grid.faces_z[i].active && !grid.faces_z[i].is_dirichlet { state.uz[i] += delta.uz[i]; } }
        }
        for sp in 0..usp_p.len() { state.v22.u_split_plus[sp] += delta.usp[sp]; }
        for i in 0..ng { state.v22.gl_ghost_g[i] += delta.g[i]; }
        for i in 0..delta.w.len() { state.v22.edge_slip_w[i] += delta.w[i]; }
    }

    // Commit final velocities & accelerations.
    for i in 0..grid.n_fx {
        if grid.faces_x[i].active && !grid.faces_x[i].is_dirichlet {
            state.hht_state.ax[i] = c0 * (state.ux[i] - ux_p[i]);
            state.vx[i] = vx_p[i] + gamma * dt_sub * state.hht_state.ax[i];
        }
    }
    for i in 0..grid.n_fy {
        if grid.faces_y[i].active && !grid.faces_y[i].is_dirichlet {
            state.hht_state.ay[i] = c0 * (state.uy[i] - uy_p[i]);
            state.vy[i] = vy_p[i] + gamma * dt_sub * state.hht_state.ay[i];
        }
    }
    if !is_ps2d {
        for i in 0..grid.n_fz {
            if grid.faces_z[i].active && !grid.faces_z[i].is_dirichlet {
                state.hht_state.az[i] = c0 * (state.uz[i] - uz_p[i]);
                state.vz[i] = vz_p[i] + gamma * dt_sub * state.hht_state.az[i];
            }
        }
    }
    for sp in 0..usp_p.len() {
        state.v22.hht_a_split_plus[sp] = c0 * (state.v22.u_split_plus[sp] - usp_p[sp]);
        state.v22.v_split_plus[sp] = vsp_p[sp] + gamma * dt_sub * state.v22.hht_a_split_plus[sp];
    }
    for se_idx in 0..w_n.len() {
        state.v22.edge_slip_w_dot[se_idx] = (state.v22.edge_slip_w[se_idx] - w_n[se_idx]) * inv_dt_slip;
    }

    state.v22.last_interface_energy_j = last_ev.e_if;
    state.v22.min_deformation_jacobian = last_ev.min_jacobian;
    state.v22.max_green_lagrange_strain = last_ev.max_gl_strain;
    state.forces_valid = false;
    Ok(())
}

// ============================================================================
// Kinetic Energy, H_mel, and Cell Observable Reconstruction (with fields 14/15/16)
// ============================================================================

pub fn compute_v22_kinetic_energy(
    grid: &StaggeredVirieuxGrid,
    state: &StaggeredMechanicalState,
) -> f64 {
    let mut ke = grid.kinetic_energy(&state.vx, &state.vy, &state.vz);
    for (sp, sf) in grid.v22.split_faces.iter().enumerate() {
        if sp < state.v22.v_split_plus.len() {
            ke += 0.5 * sf.mass_plus * state.v22.v_split_plus[sp].powi(2);
        }
    }
    ke
}

/// Evaluate exact `H_mel` on `mech_grid` and `(e_el, e_mel, e_kin_el)` for v2.2 states.
#[allow(clippy::too_many_arguments)]
pub fn eval_v22_h_mel_and_energies(
    grid: &StaggeredVirieuxGrid,
    state: &mut StaggeredMechanicalState,
    mag_src: MechanicalMagneticSource<'_>,
    drives: &AcousticDriveEvaluator,
    t_s: f64,
    scratch: &mut ForceEvalScratch,
    mut h_mel_mech_out: Option<&mut Vec<[f64; 3]>>,
    mut layer_h_out: Option<&mut [&mut [[f64; 3]]]>,
    compute_load_potential: bool,
) -> Result<MechanicalEnergySummary, EngineError> {
    let nc = grid.cell_count();
    let ng = grid.ghost_edges.len();
    state.v22.ensure_sizes(&grid.v22, ng);
    scratch.ensure_sizes(grid);
    drives.eval_stresses_and_tractions(
        t_s, nc, ng, &mut scratch.cell_drive_stress, &mut scratch.ghost_tractions,
    )?;
    let cell_drv_opt = (!scratch.cell_drive_stress.is_empty()).then_some(scratch.cell_drive_stress.as_slice());
    let dyn_tr_opt = drives.has_ghost_tractions.then_some(&scratch.ghost_tractions);

    let mut cache = V22CellStateCache::default();
    let solve_slip = !(grid.v22.has_schoenberg
        && grid.v22.slip_edges.iter().any(SchoenbergEdgeSlip::has_viscous_memory));
    let ev = solve_v22_auxiliary_closure(
        grid, &state.ux, &state.uy, &state.uz, &state.v22.u_split_plus,
        None, mag_src, cell_drv_opt, dyn_tr_opt, 1.0, true, solve_slip,
        &mut state.v22.edge_slip_w, &mut state.v22.gl_ghost_g, &mut cache,
    )?;

    let e_mel = match mag_src {
        MechanicalMagneticSource::None => 0.0,
        MechanicalMagneticSource::SingleGrid { m_mech, ani_mech } => {
            if let Some(h_out) = h_mel_mech_out.as_deref_mut() {
                grid.compute_h_mel_on_mech_grid_with_drives(
                    m_mech, ani_mech, &cache.e_voigt, &cache.cell_omega, cell_drv_opt, true, h_out,
                )
            } else {
                ev.e_mel
            }
        }
        MechanicalMagneticSource::Multilayer { table, layer_ms } => {
            grid.accumulate_h_mel_multilayer(
                table, layer_ms, &cache.e_voigt, &cache.cell_omega, cell_drv_opt, true,
                layer_h_out.as_deref_mut(), None,
            )
        }
    };

    state.v22.last_interface_energy_j = ev.e_if;
    state.v22.min_deformation_jacobian = ev.min_jacobian;
    state.v22.max_green_lagrange_strain = ev.max_gl_strain;
    scratch.static_load_potential_j = if compute_load_potential {
        let dynamic_ghost = dyn_tr_opt.map(|g| (g.t_p_on_q.as_slice(), g.t_q_on_p.as_slice()));
        grid.static_load_potential_j(
            state,
            &cache.e_voigt,
            mag_src,
            cell_drv_opt,
            dynamic_ghost,
            drives.face_load_potential_j(grid, t_s, &state.ux, &state.uy, &state.uz)?,
            true,
        )
    } else {
        0.0
    };
    let e_kin_el = compute_v22_kinetic_energy(grid, state);

    Ok(MechanicalEnergySummary {
        e_el: ev.e_el_bulk + ev.e_if,
        e_mel,
        e_kin_el,
        elastic_residual_norm: state.last_elastic_residual_norm,
        e_elec: 0.0,
        h_piezo: 0.0,
        gauss_residual_norm: 0.0,
        max_abs_phi_e_v: 0.0,
    })
}

/// Reconstruct all cell-centered observables (including v2.2 `gl_strain_voigt`, `pk2_stress_voigt`,
/// `pk1_stress_9`, exact split-face `u`/`u_dot`, `eps_tensor` = `E` tensor shear, `sigma_tensor` = `S` PK2,
/// and exact `E_el = int Psi dV0 + E_if`).
#[allow(clippy::too_many_arguments)]
pub fn reconstruct_v22_cell_observables(
    grid: &StaggeredVirieuxGrid,
    state: &mut StaggeredMechanicalState,
    mag_src: MechanicalMagneticSource<'_>,
    drives: &AcousticDriveEvaluator,
    t_s: f64,
    scratch: &mut ForceEvalScratch,
    native_density: Option<&mut [Vec<f64>]>,
) -> Result<(ReconstructedCellMechanics, Vec<[f64; 6]>, Vec<[f64; 6]>, Vec<[f64; 9]>), EngineError> {
    let nc = grid.cell_count();
    let ng = grid.ghost_edges.len();
    let is_ps2d = grid.layout == FdmMechanicalLayoutIR::PlaneStress2D;
    state.v22.ensure_sizes(&grid.v22, ng);
    scratch.ensure_sizes(grid);
    drives.eval_stresses_and_tractions(
        t_s, nc, ng, &mut scratch.cell_drive_stress, &mut scratch.ghost_tractions,
    )?;
    let cell_drv_opt = (!scratch.cell_drive_stress.is_empty()).then_some(scratch.cell_drive_stress.as_slice());
    let dyn_tr_opt = drives.has_ghost_tractions.then_some(&scratch.ghost_tractions);

    let mut cache = V22CellStateCache::default();
    let solve_slip = !(grid.v22.has_schoenberg
        && grid.v22.slip_edges.iter().any(SchoenbergEdgeSlip::has_viscous_memory));
    let ev = solve_v22_auxiliary_closure(
        grid, &state.ux, &state.uy, &state.uz, &state.v22.u_split_plus,
        None, mag_src, cell_drv_opt, dyn_tr_opt, 1.0, true, solve_slip,
        &mut state.v22.edge_slip_w, &mut state.v22.gl_ghost_g, &mut cache,
    )?;

    let mut u = vec![[0.0_f64; 3]; nc];
    let mut u_dot = vec![[0.0_f64; 3]; nc];
    let mut eps_tensor = vec![[0.0_f64; 6]; nc];
    let mut sigma_tensor = vec![[0.0_f64; 6]; nc];
    let mut gl_strain_voigt = vec![[0.0_f64; 6]; nc];
    let mut pk2_stress_voigt = vec![[0.0_f64; 6]; nc];
    let mut pk1_stress_9 = vec![[0.0_f64; 9]; nc];
    let mut eden_el = vec![0.0_f64; nc];
    let mut eden_mel = vec![0.0_f64; nc];
    let mut eden_kin_el = vec![0.0_f64; nc];
    let mut pressure = vec![0.0_f64; nc];

    for iz in 0..grid.nz {
        for iy in 0..grid.ny {
            for ix in 0..grid.nx {
                let c = grid.cell_idx(ix, iy, iz);
                let Some(mat) = grid.cell_material(c) else {
                    continue;
                };
                let (ux0, ux1) = read_cell_normal_pair(grid, 0, ix, iy, iz, &state.ux, &state.v22.u_split_plus);
                let (uy0, uy1) = read_cell_normal_pair(grid, 1, ix, iy, iz, &state.uy, &state.v22.u_split_plus);
                let (uz0, uz1) = if is_ps2d {
                    (0.0, 0.0)
                } else {
                    read_cell_normal_pair(grid, 2, ix, iy, iz, &state.uz, &state.v22.u_split_plus)
                };
                u[c] = [0.5 * (ux0 + ux1), 0.5 * (uy0 + uy1), 0.5 * (uz0 + uz1)];

                let (vx0, vx1) = read_cell_normal_pair(grid, 0, ix, iy, iz, &state.vx, &state.v22.v_split_plus);
                let (vy0, vy1) = read_cell_normal_pair(grid, 1, ix, iy, iz, &state.vy, &state.v22.v_split_plus);
                let (vz0, vz1) = if is_ps2d {
                    (0.0, 0.0)
                } else {
                    read_cell_normal_pair(grid, 2, ix, iy, iz, &state.vz, &state.v22.v_split_plus)
                };
                u_dot[c] = [0.5 * (vx0 + vx1), 0.5 * (vy0 + vy1), 0.5 * (vz0 + vz1)];
                eden_kin_el[c] = 0.25 * mat.density * (vx0 * vx0 + vx1 * vx1 + vy0 * vy0 + vy1 * vy1 + vz0 * vz0 + vz1 * vz1);

                let e_v = cache.e_voigt[c];
                gl_strain_voigt[c] = e_v;
                eps_tensor[c] = [
                    e_v[0], e_v[1], e_v[2],
                    0.5 * e_v[3], 0.5 * e_v[4], 0.5 * e_v[5],
                ];
                let s_v = cache.s_voigt[c];
                pk2_stress_voigt[c] = s_v;
                sigma_tensor[c] = s_v;
                // Snapshot PK1 is the elastic pair P = F S_el. Keep the total
                // stress cache above for Newton/residual calculations only.
                let mid_idx = (grid.material_id_mask[c] - 1) as usize;
                let mat_kin = grid
                    .v22
                    .mat_kinematics
                    .get(mid_idx)
                    .copied()
                    .unwrap_or(grid.v22.kinematics);
                let p = if mat_kin == ElasticKinematicsIR::GreenLagrange {
                    mul_3x3(&cache.f_mat[c], &voigt6_to_sym3(&s_v))
                } else {
                    cache.p_mat[c]
                };
                pk1_stress_9[c] = [
                    p[0][0], p[0][1], p[0][2],
                    p[1][0], p[1][1], p[1][2],
                    p[2][0], p[2][1], p[2][2],
                ];
                eden_el[c] = cache.psi_cell[c];
                pressure[c] = -(s_v[0] + s_v[1] + s_v[2]) / 3.0;
            }
        }
    }

    // Partition interface energy density 50/50 across cells sharing each interface face so
    // `sum_c V_c * eden_el[c] == e_el_bulk + e_if` identically!
    if grid.v22.has_schoenberg && ev.e_if != 0.0 && !grid.v22.split_faces.is_empty() {
        let mut per_face_if = vec![0.0_f64; grid.v22.split_faces.len()];
        for (sp, sf) in grid.v22.split_faces.iter().enumerate() {
            let u_m = match sf.axis {
                0 => state.ux[sf.face_idx],
                1 => state.uy[sf.face_idx],
                2 => state.uz[sf.face_idx],
                _ => 0.0,
            };
            let wn = state.v22.u_split_plus[sp] - u_m;
            per_face_if[sp] += 0.5 * sf.area * sf.k_nn * wn * wn;
        }
        for (se_idx, se) in grid.v22.slip_edges.iter().enumerate() {
            let w = state.v22.edge_slip_w[se_idx];
            let ee = 0.5 * se.area_e * se.k_slip * w * w;
            let cnt = se.adj_split_count as usize;
            if cnt > 0 {
                let share = ee / (cnt as f64);
                for k in 0..cnt {
                    per_face_if[se.adj_splits[k]] += share;
                }
            }
        }
        let inv_2vc = 0.5 / grid.vc;
        for (sp, sf) in grid.v22.split_faces.iter().enumerate() {
            let d_e = per_face_if[sp] * inv_2vc;
            eden_el[sf.c_minus] += d_e;
            eden_el[sf.c_plus] += d_e;
        }
    }

    let mut e_mel_total = 0.0_f64;
    match mag_src {
        MechanicalMagneticSource::None => {}
        MechanicalMagneticSource::SingleGrid { m_mech, ani_mech } => {
            for c in 0..nc {
                let Some(mat) = grid.cell_material(c) else { continue };
                if !mat.is_ferromagnet || ani_mech[c].ms <= 0.0 { continue; }
                let (e_sym, _, _) = mat.eval_symmetric_mel(m_mech[c], cache.e_voigt[c]);
                let mut e_rot = 0.0;
                if mat.include_lattice_rotation && grid.include_lattice_rotation {
                    let (er, _, _) = eval_melcher_rotational_o2(m_mech[c], cache.cell_omega[c], &ani_mech[c]);
                    e_rot = er;
                }
                let mut e_shape = 0.0;
                if mat.include_shape_rotation && grid.has_any_shape_rotation {
                    let (es, _, _, _) = eval_shape_rotation_o2(
                        m_mech[c], cache.e_voigt[c], cache.cell_omega[c], mat.shape_normal, ani_mech[c].ms,
                    );
                    e_shape = es;
                }
                eden_mel[c] = e_sym + e_rot + e_shape;
                e_mel_total += grid.vc * eden_mel[c];
            }
        }
        MechanicalMagneticSource::Multilayer { table, layer_ms } => {
            e_mel_total = grid.accumulate_multilayer_mel_outputs(
                table, layer_ms, &cache.e_voigt, &cache.cell_omega, cell_drv_opt, true,
                None, Some(&mut eden_mel), native_density,
            );
        }
    }

    let mut omega_lat_dot = Vec::new();
    grid.compute_cell_omega_lat(&state.vx, &state.vy, &state.vz, None, &mut omega_lat_dot);
    let sigma_edh = vec![[0.0_f64; 3]; nc];
    let e_kin_el = compute_v22_kinetic_energy(grid, state);

    state.v22.last_interface_energy_j = ev.e_if;
    state.v22.min_deformation_jacobian = ev.min_jacobian;
    state.v22.max_green_lagrange_strain = ev.max_gl_strain;

    let rec = ReconstructedCellMechanics {
        mech_cells: [grid.nx, grid.ny, grid.nz],
        mech_cell_m: grid.cell_m,
        mech_origin_m: grid.origin,
        u,
        u_dot,
        eps_tensor,
        sigma_tensor,
        eden_el,
        eden_mel,
        eden_kin_el,
        omega_rot: cache.cell_omega,
        sigma_rot: cache.cell_mel_rot,
        omega_lat_dot,
        sigma_edh,
        pressure,
        gl_strain_voigt: gl_strain_voigt.clone(),
        pk2_stress_voigt: pk2_stress_voigt.clone(),
        pk1_stress_9: pk1_stress_9.clone(),
        phi_e: vec![0.0; nc],
        e_field: vec![[0.0; 3]; nc],
        d_field: vec![[0.0; 3]; nc],
        energies: MechanicalEnergySummary {
            e_el: ev.e_el_bulk + ev.e_if,
            e_mel: e_mel_total,
            e_kin_el,
            elastic_residual_norm: state.last_elastic_residual_norm,
            e_elec: 0.0,
            h_piezo: 0.0,
            gauss_residual_norm: 0.0,
            max_abs_phi_e_v: 0.0,
        },
    };
    Ok((rec, gl_strain_voigt, pk2_stress_voigt, pk1_stress_9))
}

/// Read current v2.2 telemetry from engine + state.
pub fn get_v22_telemetry(
    grid: &StaggeredVirieuxGrid,
    state: &StaggeredMechanicalState,
) -> FdmV22Telemetry {
    FdmV22Telemetry {
        green_lagrange_active: grid.v22.has_green_lagrange,
        schoenberg_interface_count: grid.v22.interfaces.len() as u32,
        last_newton_iterations: state.v22.last_newton_iterations,
        total_newton_iterations: state.v22.total_newton_iterations,
        last_newton_rel_residual: state.v22.last_newton_rel_residual,
        interface_energy_j: state.v22.last_interface_energy_j,
        min_deformation_jacobian: state.v22.min_deformation_jacobian,
        max_green_lagrange_strain: state.v22.max_green_lagrange_strain,
    }
}

#[cfg(test)]
mod normal_dashpot_tests {
    use super::{damp_split_pair, slip_increment};

    #[test]
    fn only_a_positive_interval_advances_viscous_slip() {
        let w = 3.1e-12;
        let (gamma, gamma_dot) = (2.3e-4, 1.2e8);
        let (h, mu, eta, k) = (1.0e-8, 2.7e10, 5.4e-4, 1.0e18);
        let traction = mu * gamma + eta * gamma_dot;
        let stiffness = k + mu / h;
        assert!(slip_increment(w, traction, stiffness, eta / h, 0.0).is_none());
        assert!(slip_increment(w, traction, stiffness, 0.0, 1.0e-14).is_none());
        for drag in [0.0, 2.0e6] {
            let dt = 8.0e-14;
            let (new, rate) = slip_increment(w, traction, stiffness, drag + eta / h, dt).unwrap();
            let bulk = mu * (gamma - new / h) + eta * (gamma_dot - rate / h);
            let surface = k * new + drag * rate;
            assert!((bulk - surface).abs() < 1.0e-8);
            assert!(((new - w) / dt - rate).abs() < 1.0e-13);
        }
    }

    #[test]
    fn exact_decay_preserves_momentum_and_removes_only_relative_kinetic_energy() {
        let (vm, vp, mm, mp) = (-1.25, 0.75, 2.0, 3.0);
        let reduced = mm * mp / (mm + mp);
        for x in [0.0_f64, 1.0e-8, 0.04, 1.0, 30.0, 1.0e6] {
            let (a, b) = damp_split_pair(vm, vp, mm, mp, x * reduced);
            assert!((mm * a + mp * b - (mm * vm + mp * vp)).abs() < 2.0e-15);
            assert!((b - a - (vp - vm) * (-x).exp()).abs() < 1.0e-15);
            let loss = 0.5 * (mm * (vm * vm - a * a) + mp * (vp * vp - b * b));
            let exact = -0.5 * reduced * (vp - vm).powi(2) * (-2.0 * x).exp_m1();
            assert!(loss >= 0.0 && (loss - exact).abs() < 2.0e-15);
            let (c, d) = damp_split_pair(a, b, mm, mp, x * reduced);
            let (e, f) = damp_split_pair(vm, vp, mm, mp, 2.0 * x * reduced);
            assert!((c - e).abs() < 1.0e-15 && (d - f).abs() < 1.0e-15);
        }
    }

    #[test]
    fn weak_damping_transfers_a_nonzero_impulse_to_the_stationary_side() {
        let (a, _) = damp_split_pair(0.0, 1.0, 1.0, 1.0, 1.0e-20);
        assert!((a / 1.0e-20 - 1.0).abs() < 1.0e-15);
    }
}
