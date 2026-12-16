//! Full 4-subgrid Lisitsa–Vishnevskiy Lebedev staggered elastodynamics grid
//! (`FdmMechanicalLayoutIR::Lebedev4Grid`, spec `03` §1.2 Wariant B).
//!
//! Collocates all 6 Voigt strain/stress components and 3 rotation components at
//! 4 complementary stress families (`cell centers`, `x-edges`, `y-edges`, `z-edges`),
//! paired with 4 full 3-component displacement/velocity subgrids (`vertices`,
//! `x-faces`, `y-faces`, `z-faces`).
//!
//! Guarantees:
//! - Exact `theta_c == 1.0` everywhere with NO anisotropic clipping even across
//!   extreme heterogeneous triclinic interfaces (harmonic 6x6 compliance averaging
//!   `C_q^eff = (mean C_c^{-1})^{-1}` is strictly SPD by convexity of matrix inversion).
//! - Exact variational Schur free-surface elimination on boundary edge stress nodes
//!   (1-axis 3x3 and 2-axis 5x5 SPD Schur complements), yielding exact zero traction,
//!   exact uniform equilibrium on free triclinic cubes, strict global PSD stiffness,
//!   and machine-precision power identity `dE_el/dt + <F, v> == 0`.

use fullmag_ir::{
    FdmElastodynamicsPlanIR, MechanicalBoundaryConditionIR, MechanicalLoadIR,
};

use crate::{EngineError, MU0};

use super::staggered_grid::{
    eval_melcher_rotational_o2, CellMagneticAnisotropy, ElasticMaterialData,
    StaggeredVirieuxGrid,
};

/// Invert a symmetric positive-definite `N x N` matrix (`N <= 6`) via Gauss-Jordan
/// with partial pivoting.
fn invert_nxn<const N: usize>(a: &[[f64; N]; N]) -> Result<[[f64; N]; N], EngineError> {
    let mut aug = [[0.0_f64; N]; N];
    let mut inv = [[0.0_f64; N]; N];
    for i in 0..N {
        for j in 0..N {
            aug[i][j] = a[i][j];
        }
        inv[i][i] = 1.0;
    }
    for col in 0..N {
        let mut piv = col;
        let mut max_v = aug[col][col].abs();
        for row in (col + 1)..N {
            let v = aug[row][col].abs();
            if v > max_v {
                max_v = v;
                piv = row;
            }
        }
        if !max_v.is_finite() || max_v <= 1.0e-300 {
            return Err(EngineError::new(format!(
                "Lebedev4Grid singular {N}x{N} elastic compliance/stiffness matrix"
            )));
        }
        if piv != col {
            aug.swap(col, piv);
            inv.swap(col, piv);
        }
        let inv_diag = 1.0 / aug[col][col];
        for j in 0..N {
            aug[col][j] *= inv_diag;
            inv[col][j] *= inv_diag;
        }
        for row in 0..N {
            if row == col {
                continue;
            }
            let f = aug[row][col];
            if f != 0.0 {
                for j in 0..N {
                    aug[row][j] -= f * aug[col][j];
                    inv[row][j] -= f * inv[col][j];
                }
            }
        }
    }
    // Enforce exact symmetry.
    for i in 0..N {
        for j in (i + 1)..N {
            let avg = 0.5 * (inv[i][j] + inv[j][i]);
            inv[i][j] = avg;
            inv[j][i] = avg;
        }
    }
    Ok(inv)
}

/// Solve small `N x N` linear system `A x = b` (`N <= 6`).
fn solve_nxn<const N: usize>(mut a: [[f64; N]; N], mut b: [f64; N]) -> [f64; N] {
    for col in 0..N {
        let mut piv = col;
        let mut max_v = a[col][col].abs();
        for row in (col + 1)..N {
            let v = a[row][col].abs();
            if v > max_v {
                max_v = v;
                piv = row;
            }
        }
        if max_v <= 1.0e-300 {
            continue;
        }
        if piv != col {
            a.swap(col, piv);
            b.swap(col, piv);
        }
        for row in (col + 1)..N {
            let f = a[row][col] / a[col][col];
            for j in col..N {
                a[row][j] -= f * a[col][j];
            }
            b[row] -= f * b[col];
        }
    }
    let mut x = [0.0_f64; N];
    for i in (0..N).rev() {
        let mut s = b[i];
        for j in (i + 1)..N {
            s -= a[i][j] * x[j];
        }
        x[i] = if a[i][i].abs() > 1.0e-300 {
            s / a[i][i]
        } else {
            0.0
        };
    }
    x
}

/// Metadata for a displacement node on one of the 4 Lebedev subgrids.
#[derive(Debug, Clone, Copy)]
pub struct LebedevDispNode {
    pub active: bool,
    pub mass: f64,
    pub rayleigh_damping: f64,
    pub dirichlet_mask: [bool; 3],
    pub dirichlet_value: [f64; 3],
    pub static_force: [f64; 3],
    pub pos: [f64; 3],
}

/// Boundary closure category for a collocated 6-component Lebedev stress node.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LebedevStressBoundary {
    /// All 3 derivative axes `(x, y, z)` have both `minus` and `plus` displacement nodes.
    Full3D,
    /// Exactly 1 axis (`0=x, 1=y, 2=z`) lacks one displacement neighbor -> 3x3 Schur free surface.
    FreeOneAxis(usize),
    /// Exactly 2 axes lack neighbors; only `known_axis` (`0=x, 1=y, 2=z`) has both neighbors -> 5x5 Schur corner.
    FreeTwoAxes(usize),
}

/// A collocated 6-component stress/strain node in one of the 4 Lebedev stress families.
#[derive(Debug, Clone)]
pub struct LebedevStressNode {
    pub family: u8,
    pub volume: f64,
    pub boundary: LebedevStressBoundary,
    /// For each derivative axis `a in 0..3`: `(subgrid_id, idx_minus, idx_plus)` (`usize::MAX` if absent).
    pub disp_subgrid: [u8; 3],
    pub disp_minus: [usize; 3],
    pub disp_plus: [usize; 3],
    /// Optional clamped/prescribed Dirichlet face displacement when `disp_minus[a]` or `disp_plus[a]`
    /// lies outside a full-Dirichlet boundary face (half-cell stencil `(u_in - u_dir) / (0.5 * h)`).
    pub dirichlet_face_minus: [Option<[f64; 3]>; 3],
    pub dirichlet_face_plus: [Option<[f64; 3]>; 3],
    /// Incident mechanical cell indices (`1` for cell centers, `1..=4` for edge families).
    pub cells: [usize; 4],
    pub n_cells: u8,
    /// Exact harmonic 6x6 lab-frame stiffness `C_q^eff = (mean C_c^{-1})^{-1}` (strictly SPD, `theta == 1.0`).
    pub c_eff: [[f64; 6]; 6],
    /// Exact harmonic 6x6 lab-frame Kelvin-Voigt viscosity `eta_q^eff` (0 if any incident cell inviscid).
    pub eta_eff: [[f64; 6]; 6],
    pub has_viscosity: bool,
}

/// Persistent 4-subgrid displacement/velocity state for `Lebedev4Grid`.
#[derive(Debug, Clone, Default)]
pub struct Lebedev4State {
    pub u: [Vec<[f64; 3]>; 4],
    pub v: [Vec<[f64; 3]>; 4],
    pub f_cache: [Vec<[f64; 3]>; 4],
    pub forces_valid: bool,
}

impl Lebedev4State {
    pub fn zeros(grid: &Lebedev4Grid) -> Self {
        let mut st = Self {
            u: std::array::from_fn(|s| vec![[0.0; 3]; grid.disp_nodes[s].len()]),
            v: std::array::from_fn(|s| vec![[0.0; 3]; grid.disp_nodes[s].len()]),
            f_cache: std::array::from_fn(|s| vec![[0.0; 3]; grid.disp_nodes[s].len()]),
            forces_valid: false,
        };
        st.enforce_dirichlet(grid);
        st
    }

    pub fn enforce_dirichlet(&mut self, grid: &Lebedev4Grid) {
        for s in 0..4 {
            for (i, node) in grid.disp_nodes[s].iter().enumerate() {
                if !node.active {
                    self.u[s][i] = [0.0; 3];
                    self.v[s][i] = [0.0; 3];
                } else {
                    for a in 0..3 {
                        if node.dirichlet_mask[a] {
                            self.u[s][i][a] = node.dirichlet_value[a];
                            self.v[s][i][a] = 0.0;
                        }
                    }
                }
            }
        }
    }
}

/// Complete 4-subgrid Lisitsa–Vishnevskiy Lebedev staggered operator.
#[derive(Debug, Clone)]
pub struct Lebedev4Grid {
    pub nx: usize,
    pub ny: usize,
    pub nz: usize,
    pub cell_m: [f64; 3],
    pub origin: [f64; 3],
    pub vc: f64,
    pub periodic: [bool; 3],
    pub sub_dims: [[usize; 3]; 4],
    pub disp_nodes: [Vec<LebedevDispNode>; 4],
    pub stress_nodes: Vec<LebedevStressNode>,
    /// Index into `stress_nodes` for cell center `c` (`usize::MAX` if air).
    pub cell_center_stress_idx: Vec<usize>,
    pub materials: Vec<ElasticMaterialData>,
    pub material_id_mask: Vec<u16>,
    pub include_lattice_rotation: bool,
    pub prescribed_stress_load: [f64; 6],
    has_body_force: bool,
    pub has_any_viscosity: bool,
}

impl Lebedev4Grid {
    pub fn build(
        plan: &FdmElastodynamicsPlanIR,
        virieux: &StaggeredVirieuxGrid,
    ) -> Result<Self, EngineError> {
        let nx = virieux.nx;
        let ny = virieux.ny;
        let nz = virieux.nz;
        let cell_m = virieux.cell_m;
        let origin = virieux.origin;
        let vc = virieux.vc;
        let periodic = virieux.periodic;
        let n_cells = nx * ny * nz;

        let sub_dims: [[usize; 3]; 4] = [
            [
                if periodic[0] { nx } else { nx + 1 },
                if periodic[1] { ny } else { ny + 1 },
                if periodic[2] { nz } else { nz + 1 },
            ],
            [if periodic[0] { nx } else { nx + 1 }, ny, nz],
            [nx, if periodic[1] { ny } else { ny + 1 }, nz],
            [nx, ny, if periodic[2] { nz } else { nz + 1 }],
        ];

        let sub_idx = |s: usize, ix: usize, iy: usize, iz: usize| -> usize {
            let [dx, dy, _] = sub_dims[s];
            iz * dy * dx + iy * dx + ix
        };

        let sub_pos = |s: usize, ix: usize, iy: usize, iz: usize| -> [f64; 3] {
            let off = match s {
                0 => [0.0, 0.0, 0.0],
                1 => [0.0, 0.5, 0.5],
                2 => [0.5, 0.0, 0.5],
                3 => [0.5, 0.5, 0.0],
                _ => unreachable!(),
            };
            [
                origin[0] + (ix as f64 + off[0]) * cell_m[0],
                origin[1] + (iy as f64 + off[1]) * cell_m[1],
                origin[2] + (iz as f64 + off[2]) * cell_m[2],
            ]
        };

        let mut disp_nodes: [Vec<LebedevDispNode>; 4] = std::array::from_fn(|s| {
            let [dx, dy, dz] = sub_dims[s];
            let mut v = Vec::with_capacity(dx * dy * dz);
            for iz in 0..dz {
                for iy in 0..dy {
                    for ix in 0..dx {
                        v.push(LebedevDispNode {
                            active: false,
                            mass: 0.0,
                            rayleigh_damping: 0.0,
                            dirichlet_mask: [false; 3],
                            dirichlet_value: [0.0; 3],
                            static_force: [0.0; 3],
                            pos: sub_pos(s, ix, iy, iz),
                        });
                    }
                }
            }
            v
        });

        let mut body_force = [0.0_f64; 3];
        for load in &plan.loads {
            if let MechanicalLoadIR::BodyForce { f } = load {
                for a in 0..3 {
                    body_force[a] += f[a];
                }
            }
        }

        // Accumulate exact cell mass (0.25 * rho * vc per subgrid) and body force onto all 4 subgrids.
        let mut damp_num: [Vec<f64>; 4] =
            std::array::from_fn(|s| vec![0.0_f64; disp_nodes[s].len()]);
        let wrap = |idx: usize, dim: usize, per: bool| -> usize {
            if per {
                idx % dim
            } else {
                idx
            }
        };

        let mut mat_bounds: Vec<([f64; 3], [f64; 3], bool)> =
            vec![([f64::INFINITY; 3], [f64::NEG_INFINITY; 3], false); virieux.materials.len() + 1];
        let mut mat_cell_min: Vec<[usize; 3]> = vec![[usize::MAX; 3]; virieux.materials.len() + 1];
        let mut mat_cell_max: Vec<[usize; 3]> = vec![[0usize; 3]; virieux.materials.len() + 1];

        for iz in 0..nz {
            for iy in 0..ny {
                for ix in 0..nx {
                    let c = virieux.cell_idx(ix, iy, iz);
                    let Some(mat) = virieux.cell_material(c) else {
                        continue;
                    };
                    let mid = mat.material_id;
                    let mb = &mut mat_bounds[mid as usize];
                    mb.2 = true;
                    let c_min = [
                        origin[0] + ix as f64 * cell_m[0],
                        origin[1] + iy as f64 * cell_m[1],
                        origin[2] + iz as f64 * cell_m[2],
                    ];
                    let c_max = [
                        c_min[0] + cell_m[0],
                        c_min[1] + cell_m[1],
                        c_min[2] + cell_m[2],
                    ];
                    let c_idx = [ix, iy, iz];
                    for a in 0..3 {
                        mb.0[a] = mb.0[a].min(c_min[a]);
                        mb.1[a] = mb.1[a].max(c_max[a]);
                        mat_cell_min[mid as usize][a] = mat_cell_min[mid as usize][a].min(c_idx[a]);
                        mat_cell_max[mid as usize][a] = mat_cell_max[mid as usize][a].max(c_idx[a]);
                    }
                    let cell_mass = mat.density * vc;
                    let cell_bf = [body_force[0] * vc, body_force[1] * vc, body_force[2] * vc];

                    // Subgrid 0: 8 vertices (each gets 1/32 of cell mass)
                    let m0 = cell_mass / 32.0;
                    for dz in 0..=1 {
                        for dy in 0..=1 {
                            for dx in 0..=1 {
                                let i = sub_idx(
                                    0,
                                    wrap(ix + dx, nx, periodic[0]),
                                    wrap(iy + dy, ny, periodic[1]),
                                    wrap(iz + dz, nz, periodic[2]),
                                );
                                disp_nodes[0][i].active = true;
                                disp_nodes[0][i].mass += m0;
                                damp_num[0][i] += m0 * mat.rayleigh_mass_damping;
                                for a in 0..3 {
                                    disp_nodes[0][i].static_force[a] += cell_bf[a] / 32.0;
                                }
                            }
                        }
                    }
                    // Subgrid 1: 2 x-faces (each gets 1/8 of cell mass)
                    let m1 = cell_mass / 8.0;
                    for dx in 0..=1 {
                        let i = sub_idx(1, wrap(ix + dx, nx, periodic[0]), iy, iz);
                        disp_nodes[1][i].active = true;
                        disp_nodes[1][i].mass += m1;
                        damp_num[1][i] += m1 * mat.rayleigh_mass_damping;
                        for a in 0..3 {
                            disp_nodes[1][i].static_force[a] += cell_bf[a] / 8.0;
                        }
                    }
                    // Subgrid 2: 2 y-faces (each gets 1/8 of cell mass)
                    for dy in 0..=1 {
                        let i = sub_idx(2, ix, wrap(iy + dy, ny, periodic[1]), iz);
                        disp_nodes[2][i].active = true;
                        disp_nodes[2][i].mass += m1;
                        damp_num[2][i] += m1 * mat.rayleigh_mass_damping;
                        for a in 0..3 {
                            disp_nodes[2][i].static_force[a] += cell_bf[a] / 8.0;
                        }
                    }
                    // Subgrid 3: 2 z-faces (each gets 1/8 of cell mass)
                    for dz in 0..=1 {
                        let i = sub_idx(3, ix, iy, wrap(iz + dz, nz, periodic[2]));
                        disp_nodes[3][i].active = true;
                        disp_nodes[3][i].mass += m1;
                        damp_num[3][i] += m1 * mat.rayleigh_mass_damping;
                        for a in 0..3 {
                            disp_nodes[3][i].static_force[a] += cell_bf[a] / 8.0;
                        }
                    }
                }
            }
        }

        for s in 0..4 {
            for (i, node) in disp_nodes[s].iter_mut().enumerate() {
                if node.mass > 0.0 {
                    node.rayleigh_damping = damp_num[s][i] / node.mass;
                }
            }
        }

        // Apply Dirichlet / Clamped / RollerSymmetry boundary conditions on outer faces across all 4 subgrids
        // using the canonical `fullmag_ir::parse_mechanical_surface_spec` parser.
        let box_min = origin;
        let box_max = [
            origin[0] + nx as f64 * cell_m[0],
            origin[1] + ny as f64 * cell_m[1],
            origin[2] + nz as f64 * cell_m[2],
        ];
        let eps_pos = 1.0e-6 * cell_m[0].min(cell_m[1]).min(cell_m[2]);

        let cell_is_active = |ix: isize, iy: isize, iz: isize| -> bool {
            let resolve = |c: isize, n: usize, p: bool| -> Option<usize> {
                if c >= 0 && (c as usize) < n {
                    Some(c as usize)
                } else if p && n > 0 {
                    Some(c.rem_euclid(n as isize) as usize)
                } else {
                    None
                }
            };
            let (Some(x), Some(y), Some(z)) = (
                resolve(ix, nx, periodic[0]),
                resolve(iy, ny, periodic[1]),
                resolve(iz, nz, periodic[2]),
            ) else {
                return false;
            };
            virieux.material_id_mask[virieux.cell_idx(x, y, z)] > 0
        };

        // (owner_mat_id, face_code, u_dir, target_coord: None means all_exterior)
        let mut full_dirichlet_rules: Vec<(Option<u16>, usize, [f64; 3], Option<f64>)> = Vec::new();
        let dims = [nx, ny, nz];
        for bc in &plan.boundary_conditions {
            // Fail closed on any mechanical BC kind not implemented on Lebedev4Grid.
            let f_str = match &bc.bc {
                MechanicalBoundaryConditionIR::TractionFree { .. } => continue,
                MechanicalBoundaryConditionIR::Clamped { surface }
                | MechanicalBoundaryConditionIR::RollerSymmetry { surface }
                | MechanicalBoundaryConditionIR::PrescribedDisplacement { surface, .. } => {
                    surface.as_str()
                }
                MechanicalBoundaryConditionIR::PrescribedTraction { surface, .. } => {
                    return Err(EngineError::new(format!(
                        "Lebedev4Grid does not yet support PrescribedTraction boundary condition on surface '{surface}'"
                    )));
                }
                MechanicalBoundaryConditionIR::LysmerKuhlemeyer { surface } => {
                    return Err(EngineError::new(format!(
                        "Lebedev4Grid does not yet support LysmerKuhlemeyer boundary condition on surface '{surface}'"
                    )));
                }
                MechanicalBoundaryConditionIR::AdeCfsPml { .. } => {
                    return Err(EngineError::new(
                        "Lebedev4Grid does not yet support AdeCfsPml absorbing boundaries",
                    ));
                }
                MechanicalBoundaryConditionIR::Periodic { pair_id } => {
                    return Err(EngineError::new(format!(
                        "Lebedev4Grid does not yet support explicit Periodic pair BC '{pair_id}'"
                    )));
                }
            };
            let surface_to_parse = if f_str.trim().is_empty() {
                bc.surface.as_str()
            } else {
                f_str
            };
            let (parsed_owner, selector) = fullmag_ir::parse_mechanical_surface_spec(surface_to_parse)
                .map_err(|err| {
                    EngineError::new(format!(
                        "Lebedev4Grid cannot resolve mechanical BC surface '{surface_to_parse}': {err}"
                    ))
                })?;

            let owner_mat = if let Some(oid) = bc.object_id.as_deref().or(parsed_owner) {
                let mat_id = virieux
                    .materials
                    .iter()
                    .find(|m| m.object_id == oid || m.geometry_name == oid)
                    .map(|m| m.material_id)
                    .ok_or_else(|| {
                        EngineError::new(format!(
                            "Lebedev4Grid mechanical BC references unknown object_id '{oid}'"
                        ))
                    })?;
                let (_, _, active) = mat_bounds[mat_id as usize];
                if !active {
                    return Err(EngineError::new(format!(
                        "Lebedev4Grid mechanical BC object_id '{oid}' has no active cells on mech_grid"
                    )));
                }
                Some(mat_id)
            } else {
                None
            };

            // Register half-step boundary Dirichlet rules for Clamped / PrescribedDisplacement,
            // consistently skipping periodic axes.
            match &bc.bc {
                MechanicalBoundaryConditionIR::Clamped { .. }
                | MechanicalBoundaryConditionIR::PrescribedDisplacement { .. } => {
                    let u_val = match &bc.bc {
                        MechanicalBoundaryConditionIR::PrescribedDisplacement { u, .. } => *u,
                        _ => [0.0; 3],
                    };
                    for fc in 0..6 {
                        let axis = fc / 2;
                        let is_max = (fc % 2) == 1;
                        if periodic[axis] || (!selector.all_exterior && !selector.faces[fc]) {
                            continue;
                        }
                        let target_coord = if selector.all_exterior {
                            None
                        } else if let Some(mid) = owner_mat {
                            let (o_min, o_max, _) = mat_bounds[mid as usize];
                            Some(if is_max { o_max[axis] } else { o_min[axis] })
                        } else {
                            Some(if is_max { box_max[axis] } else { box_min[axis] })
                        };
                        full_dirichlet_rules.push((owner_mat, fc, u_val, target_coord));
                    }
                }
                _ => {}
            }

            // Constrain ONLY Lebedev displacement nodes lying on actual void/air-exposed exterior
            // voxel faces (never internal bonded interfaces between stacked objects), covering
            // both the face-center node (subgrid axis+1) and all 4 voxel corners (subgrid 0).
            for iz in 0..nz {
                for iy in 0..ny {
                    for ix in 0..nx {
                        let mid = virieux.material_id_mask[virieux.cell_idx(ix, iy, iz)];
                        if mid == 0 {
                            continue;
                        }
                        if owner_mat.is_some_and(|want| want != mid) {
                            continue;
                        }
                        let coords = [ix, iy, iz];
                        for fc in 0..6 {
                            let axis = fc / 2;
                            let is_max = (fc % 2) == 1;
                            if periodic[axis] {
                                continue;
                            }
                            if !selector.all_exterior {
                                if !selector.faces[fc] {
                                    continue;
                                }
                                let target_idx = if owner_mat.is_some() {
                                    if is_max {
                                        mat_cell_max[mid as usize][axis]
                                    } else {
                                        mat_cell_min[mid as usize][axis]
                                    }
                                } else if is_max {
                                    dims[axis] - 1
                                } else {
                                    0
                                };
                                if coords[axis] != target_idx {
                                    continue;
                                }
                            }
                            let delta = if is_max { 1isize } else { -1isize };
                            let nbr_active = match axis {
                                0 => cell_is_active(ix as isize + delta, iy as isize, iz as isize),
                                1 => cell_is_active(ix as isize, iy as isize + delta, iz as isize),
                                _ => cell_is_active(ix as isize, iy as isize, iz as isize + delta),
                            };
                            if nbr_active {
                                // Internal bonded interface face — never constrain.
                                continue;
                            }

                            let (face_sub, face_idx_node, corner_nodes): (usize, usize, [usize; 4]) = match fc {
                                0 => (
                                    1,
                                    sub_idx(1, wrap(ix, nx, periodic[0]), iy, iz),
                                    [
                                        sub_idx(0, wrap(ix, nx, periodic[0]), wrap(iy, ny, periodic[1]), wrap(iz, nz, periodic[2])),
                                        sub_idx(0, wrap(ix, nx, periodic[0]), wrap(iy + 1, ny, periodic[1]), wrap(iz, nz, periodic[2])),
                                        sub_idx(0, wrap(ix, nx, periodic[0]), wrap(iy, ny, periodic[1]), wrap(iz + 1, nz, periodic[2])),
                                        sub_idx(0, wrap(ix, nx, periodic[0]), wrap(iy + 1, ny, periodic[1]), wrap(iz + 1, nz, periodic[2])),
                                    ],
                                ),
                                1 => (
                                    1,
                                    sub_idx(1, wrap(ix + 1, nx, periodic[0]), iy, iz),
                                    [
                                        sub_idx(0, wrap(ix + 1, nx, periodic[0]), wrap(iy, ny, periodic[1]), wrap(iz, nz, periodic[2])),
                                        sub_idx(0, wrap(ix + 1, nx, periodic[0]), wrap(iy + 1, ny, periodic[1]), wrap(iz, nz, periodic[2])),
                                        sub_idx(0, wrap(ix + 1, nx, periodic[0]), wrap(iy, ny, periodic[1]), wrap(iz + 1, nz, periodic[2])),
                                        sub_idx(0, wrap(ix + 1, nx, periodic[0]), wrap(iy + 1, ny, periodic[1]), wrap(iz + 1, nz, periodic[2])),
                                    ],
                                ),
                                2 => (
                                    2,
                                    sub_idx(2, ix, wrap(iy, ny, periodic[1]), iz),
                                    [
                                        sub_idx(0, wrap(ix, nx, periodic[0]), wrap(iy, ny, periodic[1]), wrap(iz, nz, periodic[2])),
                                        sub_idx(0, wrap(ix + 1, nx, periodic[0]), wrap(iy, ny, periodic[1]), wrap(iz, nz, periodic[2])),
                                        sub_idx(0, wrap(ix, nx, periodic[0]), wrap(iy, ny, periodic[1]), wrap(iz + 1, nz, periodic[2])),
                                        sub_idx(0, wrap(ix + 1, nx, periodic[0]), wrap(iy, ny, periodic[1]), wrap(iz + 1, nz, periodic[2])),
                                    ],
                                ),
                                3 => (
                                    2,
                                    sub_idx(2, ix, wrap(iy + 1, ny, periodic[1]), iz),
                                    [
                                        sub_idx(0, wrap(ix, nx, periodic[0]), wrap(iy + 1, ny, periodic[1]), wrap(iz, nz, periodic[2])),
                                        sub_idx(0, wrap(ix + 1, nx, periodic[0]), wrap(iy + 1, ny, periodic[1]), wrap(iz, nz, periodic[2])),
                                        sub_idx(0, wrap(ix, nx, periodic[0]), wrap(iy + 1, ny, periodic[1]), wrap(iz + 1, nz, periodic[2])),
                                        sub_idx(0, wrap(ix + 1, nx, periodic[0]), wrap(iy + 1, ny, periodic[1]), wrap(iz + 1, nz, periodic[2])),
                                    ],
                                ),
                                4 => (
                                    3,
                                    sub_idx(3, ix, iy, wrap(iz, nz, periodic[2])),
                                    [
                                        sub_idx(0, wrap(ix, nx, periodic[0]), wrap(iy, ny, periodic[1]), wrap(iz, nz, periodic[2])),
                                        sub_idx(0, wrap(ix + 1, nx, periodic[0]), wrap(iy, ny, periodic[1]), wrap(iz, nz, periodic[2])),
                                        sub_idx(0, wrap(ix, nx, periodic[0]), wrap(iy + 1, ny, periodic[1]), wrap(iz, nz, periodic[2])),
                                        sub_idx(0, wrap(ix + 1, nx, periodic[0]), wrap(iy + 1, ny, periodic[1]), wrap(iz, nz, periodic[2])),
                                    ],
                                ),
                                _ => (
                                    3,
                                    sub_idx(3, ix, iy, wrap(iz + 1, nz, periodic[2])),
                                    [
                                        sub_idx(0, wrap(ix, nx, periodic[0]), wrap(iy, ny, periodic[1]), wrap(iz + 1, nz, periodic[2])),
                                        sub_idx(0, wrap(ix + 1, nx, periodic[0]), wrap(iy, ny, periodic[1]), wrap(iz + 1, nz, periodic[2])),
                                        sub_idx(0, wrap(ix, nx, periodic[0]), wrap(iy + 1, ny, periodic[1]), wrap(iz + 1, nz, periodic[2])),
                                        sub_idx(0, wrap(ix + 1, nx, periodic[0]), wrap(iy + 1, ny, periodic[1]), wrap(iz + 1, nz, periodic[2])),
                                    ],
                                ),
                            };

                            let mut apply_to = |s: usize, idx: usize| {
                                let node = &mut disp_nodes[s][idx];
                                if !node.active {
                                    return;
                                }
                                match &bc.bc {
                                    MechanicalBoundaryConditionIR::Clamped { .. } => {
                                        node.dirichlet_mask = [true, true, true];
                                        node.dirichlet_value = [0.0; 3];
                                    }
                                    MechanicalBoundaryConditionIR::RollerSymmetry { .. } => {
                                        node.dirichlet_mask[axis] = true;
                                        node.dirichlet_value[axis] = 0.0;
                                    }
                                    MechanicalBoundaryConditionIR::PrescribedDisplacement { u, .. } => {
                                        node.dirichlet_mask = [true, true, true];
                                        node.dirichlet_value = *u;
                                    }
                                    _ => {}
                                }
                            };
                            apply_to(face_sub, face_idx_node);
                            for ci in corner_nodes {
                                apply_to(0, ci);
                            }
                        }
                    }
                }
            }
        }

        // Precompute compliance C_c^{-1} and eta_c^{-1} per material for exact harmonic 6x6 homogenization.
        let mut mat_s_inv = Vec::with_capacity(virieux.materials.len());
        let mut mat_eta_inv = Vec::with_capacity(virieux.materials.len());
        for m in &virieux.materials {
            mat_s_inv.push(invert_nxn(&m.c_lab)?);
            if m.has_viscosity {
                mat_eta_inv.push(invert_nxn(&m.eta_lab).ok());
            } else {
                mat_eta_inv.push(None);
            }
        }

        let harmonize_cells = |cells: &[usize], n: usize| -> Result<([[f64; 6]; 6], [[f64; 6]; 6], bool), EngineError> {
            let inv_n = 1.0 / (n as f64);
            let mut s_avg = [[0.0_f64; 6]; 6];
            let mut all_visc = true;
            let mut all_eta_inv = true;
            let mut eta_inv_avg = [[0.0_f64; 6]; 6];
            let mut eta_arith_avg = [[0.0_f64; 6]; 6];
            for &c in &cells[..n] {
                let mid = (virieux.material_id_mask[c] - 1) as usize;
                for i in 0..6 {
                    for j in 0..6 {
                        s_avg[i][j] += inv_n * mat_s_inv[mid][i][j];
                    }
                }
                if !virieux.materials[mid].has_viscosity {
                    all_visc = false;
                } else {
                    for i in 0..6 {
                        for j in 0..6 {
                            eta_arith_avg[i][j] += inv_n * virieux.materials[mid].eta_lab[i][j];
                        }
                    }
                    if let Some(ei) = mat_eta_inv[mid] {
                        for i in 0..6 {
                            for j in 0..6 {
                                eta_inv_avg[i][j] += inv_n * ei[i][j];
                            }
                        }
                    } else {
                        all_eta_inv = false;
                    }
                }
            }
            let c_eff = invert_nxn(&s_avg)?;
            let (eta_eff, has_visc) = if all_visc {
                if all_eta_inv {
                    (invert_nxn(&eta_inv_avg).unwrap_or(eta_arith_avg), true)
                } else {
                    (eta_arith_avg, true)
                }
            } else {
                ([[0.0; 6]; 6], false)
            };
            Ok((c_eff, eta_eff, has_visc))
        };

        let active_cell_at = |ix: isize, iy: isize, iz: isize| -> Option<usize> {
            let resolve = |v: isize, n: usize, per: bool| -> Option<usize> {
                if per {
                    Some(v.rem_euclid(n as isize) as usize)
                } else if v >= 0 && (v as usize) < n {
                    Some(v as usize)
                } else {
                    None
                }
            };
            let cx = resolve(ix, nx, periodic[0])?;
            let cy = resolve(iy, ny, periodic[1])?;
            let cz = resolve(iz, nz, periodic[2])?;
            let c = virieux.cell_idx(cx, cy, cz);
            if virieux.material_id_mask[c] != 0 {
                Some(c)
            } else {
                None
            }
        };

        let active_disp_at = |s: usize, ix: isize, iy: isize, iz: isize| -> Option<usize> {
            let [dx, dy, dz] = sub_dims[s];
            let resolve = |v: isize, n: usize, per: bool| -> Option<usize> {
                if per {
                    Some(v.rem_euclid(n as isize) as usize)
                } else if v >= 0 && (v as usize) < n {
                    Some(v as usize)
                } else {
                    None
                }
            };
            let nx_i = resolve(ix, dx, periodic[0])?;
            let ny_i = resolve(iy, dy, periodic[1])?;
            let nz_i = resolve(iz, dz, periodic[2])?;
            let idx = sub_idx(s, nx_i, ny_i, nz_i);
            if disp_nodes[s][idx].active {
                Some(idx)
            } else {
                None
            }
        };

        let mut stress_nodes = Vec::new();
        let mut cell_center_stress_idx = vec![usize::MAX; n_cells];

        // Family 0: cell centers (ix + 0.5, iy + 0.5, iz + 0.5)
        for iz in 0..nz {
            for iy in 0..ny {
                for ix in 0..nx {
                    let c = virieux.cell_idx(ix, iy, iz);
                    if virieux.material_id_mask[c] == 0 {
                        continue;
                    }
                    let (c_eff, eta_eff, has_visc) = harmonize_cells(&[c], 1)?;
                    let xm = active_disp_at(1, ix as isize, iy as isize, iz as isize).unwrap_or(usize::MAX);
                    let xp = active_disp_at(1, ix as isize + 1, iy as isize, iz as isize).unwrap_or(usize::MAX);
                    let ym = active_disp_at(2, ix as isize, iy as isize, iz as isize).unwrap_or(usize::MAX);
                    let yp = active_disp_at(2, ix as isize, iy as isize + 1, iz as isize).unwrap_or(usize::MAX);
                    let zm = active_disp_at(3, ix as isize, iy as isize, iz as isize).unwrap_or(usize::MAX);
                    let zp = active_disp_at(3, ix as isize, iy as isize, iz as isize + 1).unwrap_or(usize::MAX);
                    cell_center_stress_idx[c] = stress_nodes.len();
                    stress_nodes.push(LebedevStressNode {
                        family: 0,
                        volume: 0.25 * vc,
                        boundary: LebedevStressBoundary::Full3D,
                        disp_subgrid: [1, 2, 3],
                        disp_minus: [xm, ym, zm],
                        disp_plus: [xp, yp, zp],
                        dirichlet_face_minus: [None; 3],
                        dirichlet_face_plus: [None; 3],
                        cells: [c, usize::MAX, usize::MAX, usize::MAX],
                        n_cells: 1,
                        c_eff,
                        eta_eff,
                        has_viscosity: has_visc,
                    });
                }
            }
        }

        // Families 1, 2, 3: x-edges, y-edges, z-edges
        for fam in 1u8..=3u8 {
            let dims = match fam {
                1 => [nx, if periodic[1] { ny } else { ny + 1 }, if periodic[2] { nz } else { nz + 1 }],
                2 => [if periodic[0] { nx } else { nx + 1 }, ny, if periodic[2] { nz } else { nz + 1 }],
                3 => [if periodic[0] { nx } else { nx + 1 }, if periodic[1] { ny } else { ny + 1 }, nz],
                _ => unreachable!(),
            };
            for iz in 0..dims[2] {
                for iy in 0..dims[1] {
                    for ix in 0..dims[0] {
                        let mut cells = [usize::MAX; 4];
                        let mut n_m = 0usize;
                        let cell_offsets: [(isize, isize, isize); 4] = match fam {
                            1 => [(0, -1, -1), (0, 0, -1), (0, -1, 0), (0, 0, 0)],
                            2 => [(-1, 0, -1), (0, 0, -1), (-1, 0, 0), (0, 0, 0)],
                            3 => [(-1, -1, 0), (0, -1, 0), (-1, 0, 0), (0, 0, 0)],
                            _ => unreachable!(),
                        };
                        for &(ox, oy, oz) in &cell_offsets {
                            if let Some(c) = active_cell_at(ix as isize + ox, iy as isize + oy, iz as isize + oz) {
                                cells[n_m] = c;
                                n_m += 1;
                            }
                        }
                        if n_m == 0 {
                            continue;
                        }
                        let (disp_subgrid, disp_minus, disp_plus) = match fam {
                            // x-edge (ix+1/2, iy, iz): dx->sub0, dy->sub3, dz->sub2
                            1 => (
                                [0u8, 3u8, 2u8],
                                [
                                    active_disp_at(0, ix as isize, iy as isize, iz as isize).unwrap_or(usize::MAX),
                                    active_disp_at(3, ix as isize, iy as isize - 1, iz as isize).unwrap_or(usize::MAX),
                                    active_disp_at(2, ix as isize, iy as isize, iz as isize - 1).unwrap_or(usize::MAX),
                                ],
                                [
                                    active_disp_at(0, ix as isize + 1, iy as isize, iz as isize).unwrap_or(usize::MAX),
                                    active_disp_at(3, ix as isize, iy as isize, iz as isize).unwrap_or(usize::MAX),
                                    active_disp_at(2, ix as isize, iy as isize, iz as isize).unwrap_or(usize::MAX),
                                ],
                            ),
                            // y-edge (ix, iy+1/2, iz): dx->sub3, dy->sub0, dz->sub1
                            2 => (
                                [3u8, 0u8, 1u8],
                                [
                                    active_disp_at(3, ix as isize - 1, iy as isize, iz as isize).unwrap_or(usize::MAX),
                                    active_disp_at(0, ix as isize, iy as isize, iz as isize).unwrap_or(usize::MAX),
                                    active_disp_at(1, ix as isize, iy as isize, iz as isize - 1).unwrap_or(usize::MAX),
                                ],
                                [
                                    active_disp_at(3, ix as isize, iy as isize, iz as isize).unwrap_or(usize::MAX),
                                    active_disp_at(0, ix as isize, iy as isize + 1, iz as isize).unwrap_or(usize::MAX),
                                    active_disp_at(1, ix as isize, iy as isize, iz as isize).unwrap_or(usize::MAX),
                                ],
                            ),
                            // z-edge (ix, iy, iz+1/2): dx->sub2, dy->sub1, dz->sub0
                            3 => (
                                [2u8, 1u8, 0u8],
                                [
                                    active_disp_at(2, ix as isize - 1, iy as isize, iz as isize).unwrap_or(usize::MAX),
                                    active_disp_at(1, ix as isize, iy as isize - 1, iz as isize).unwrap_or(usize::MAX),
                                    active_disp_at(0, ix as isize, iy as isize, iz as isize).unwrap_or(usize::MAX),
                                ],
                                [
                                    active_disp_at(2, ix as isize, iy as isize, iz as isize).unwrap_or(usize::MAX),
                                    active_disp_at(1, ix as isize, iy as isize, iz as isize).unwrap_or(usize::MAX),
                                    active_disp_at(0, ix as isize, iy as isize, iz as isize + 1).unwrap_or(usize::MAX),
                                ],
                            ),
                            _ => unreachable!(),
                        };

                        let mut dirichlet_face_minus = [None; 3];
                        let mut dirichlet_face_plus = [None; 3];
                        let q_pos = match fam {
                            1 => [
                                origin[0] + (ix as f64 + 0.5) * cell_m[0],
                                origin[1] + iy as f64 * cell_m[1],
                                origin[2] + iz as f64 * cell_m[2],
                            ],
                            2 => [
                                origin[0] + ix as f64 * cell_m[0],
                                origin[1] + (iy as f64 + 0.5) * cell_m[1],
                                origin[2] + iz as f64 * cell_m[2],
                            ],
                            _ => [
                                origin[0] + ix as f64 * cell_m[0],
                                origin[1] + iy as f64 * cell_m[1],
                                origin[2] + (iz as f64 + 0.5) * cell_m[2],
                            ],
                        };
                        for a in 0..3 {
                            if disp_minus[a] == usize::MAX && disp_plus[a] != usize::MAX {
                                let fc_m = 2 * a;
                                for &(owner_mat, fc, u_dir, target_coord) in &full_dirichlet_rules {
                                    let on_target =
                                        target_coord.map_or(true, |tc| (q_pos[a] - tc).abs() <= eps_pos);
                                    if fc == fc_m && on_target {
                                        let matches_owner = owner_mat.map_or(true, |mid| {
                                            cells[..n_m]
                                                .iter()
                                                .any(|&c| virieux.material_id_mask[c] == mid)
                                        });
                                        if matches_owner {
                                            dirichlet_face_minus[a] = Some(u_dir);
                                        }
                                    }
                                }
                            }
                            if disp_plus[a] == usize::MAX && disp_minus[a] != usize::MAX {
                                let fc_p = 2 * a + 1;
                                for &(owner_mat, fc, u_dir, target_coord) in &full_dirichlet_rules {
                                    let on_target =
                                        target_coord.map_or(true, |tc| (q_pos[a] - tc).abs() <= eps_pos);
                                    if fc == fc_p && on_target {
                                        let matches_owner = owner_mat.map_or(true, |mid| {
                                            cells[..n_m]
                                                .iter()
                                                .any(|&c| virieux.material_id_mask[c] == mid)
                                        });
                                        if matches_owner {
                                            dirichlet_face_plus[a] = Some(u_dir);
                                        }
                                    }
                                }
                            }
                        }

                        let has_axis = [
                            (disp_minus[0] != usize::MAX && disp_plus[0] != usize::MAX)
                                || dirichlet_face_minus[0].is_some()
                                || dirichlet_face_plus[0].is_some(),
                            (disp_minus[1] != usize::MAX && disp_plus[1] != usize::MAX)
                                || dirichlet_face_minus[1].is_some()
                                || dirichlet_face_plus[1].is_some(),
                            (disp_minus[2] != usize::MAX && disp_plus[2] != usize::MAX)
                                || dirichlet_face_minus[2].is_some()
                                || dirichlet_face_plus[2].is_some(),
                        ];
                        let n_has = usize::from(has_axis[0]) + usize::from(has_axis[1]) + usize::from(has_axis[2]);
                        let boundary = match n_has {
                            3 => LebedevStressBoundary::Full3D,
                            2 => {
                                let missing = (0..3).find(|&a| !has_axis[a]).unwrap();
                                LebedevStressBoundary::FreeOneAxis(missing)
                            }
                            1 => {
                                let known = (0..3).find(|&a| has_axis[a]).unwrap();
                                LebedevStressBoundary::FreeTwoAxes(known)
                            }
                            _ => continue,
                        };
                        let (c_eff, eta_eff, has_visc) = harmonize_cells(&cells, n_m)?;
                        stress_nodes.push(LebedevStressNode {
                            family: fam,
                            volume: 0.25 * (n_m as f64 / 4.0) * vc,
                            boundary,
                            disp_subgrid,
                            disp_minus,
                            disp_plus,
                            dirichlet_face_minus,
                            dirichlet_face_plus,
                            cells,
                            n_cells: n_m as u8,
                            c_eff,
                            eta_eff,
                            has_viscosity: has_visc,
                        });
                    }
                }
            }
        }

        let has_any_viscosity = virieux.has_any_viscosity;
        Ok(Self {
            nx,
            ny,
            nz,
            cell_m,
            origin,
            vc,
            periodic,
            sub_dims,
            disp_nodes,
            stress_nodes,
            cell_center_stress_idx,
            materials: virieux.materials.clone(),
            material_id_mask: virieux.material_id_mask.clone(),
            include_lattice_rotation: virieux.include_lattice_rotation,
            prescribed_stress_load: virieux.prescribed_stress_load,
            has_body_force: body_force.iter().any(|&v| v != 0.0),
            has_any_viscosity,
        })
    }

    #[inline]
    pub fn cell_idx(&self, ix: usize, iy: usize, iz: usize) -> usize {
        iz * self.ny * self.nx + iy * self.nx + ix
    }

    #[inline]
    pub fn cell_material(&self, c: usize) -> Option<&ElasticMaterialData> {
        let mid = self.material_id_mask[c];
        if mid == 0 {
            None
        } else {
            self.materials.get((mid - 1) as usize)
        }
    }

    /// Evaluate exact collocated `(e_voigt, omega_vec, sigma_voigt, sigma_rot)` on one stress node,
    /// applying exact variational Schur free-surface elimination on boundary edge nodes.
    fn eval_stress_node(
        &self,
        q: &LebedevStressNode,
        u: &[Vec<[f64; 3]>; 4],
        v: Option<&[Vec<[f64; 3]>; 4]>,
        p_in: [f64; 6],
        s_rot_in: [f64; 3],
        include_static_loads: bool,
    ) -> ([f64; 6], [f64; 3], [f64; 6], [f64; 3]) {
        // Compute known displacement gradients du[a][comp] = d_a u_comp (a=0..3, comp=0..3).
        let mut du = [[0.0_f64; 3]; 3];
        let mut dv = [[0.0_f64; 3]; 3];
        for a in 0..3 {
            let im = q.disp_minus[a];
            let ip = q.disp_plus[a];
            let s = q.disp_subgrid[a] as usize;
            if im != usize::MAX && ip != usize::MAX {
                let inv_h = 1.0 / self.cell_m[a];
                for c in 0..3 {
                    du[a][c] = (u[s][ip][c] - u[s][im][c]) * inv_h;
                }
                if let Some(vel) = v {
                    for c in 0..3 {
                        dv[a][c] = (vel[s][ip][c] - vel[s][im][c]) * inv_h;
                    }
                }
            } else if im == usize::MAX && ip != usize::MAX {
                if let Some(u_dir_raw) = q.dirichlet_face_minus[a] {
                    let u_dir = if include_static_loads { u_dir_raw } else { [0.0; 3] };
                    let inv_half_h = 2.0 / self.cell_m[a];
                    for c in 0..3 {
                        du[a][c] = (u[s][ip][c] - u_dir[c]) * inv_half_h;
                    }
                    if let Some(vel) = v {
                        for c in 0..3 {
                            dv[a][c] = vel[s][ip][c] * inv_half_h;
                        }
                    }
                }
            } else if ip == usize::MAX && im != usize::MAX {
                if let Some(u_dir_raw) = q.dirichlet_face_plus[a] {
                    let u_dir = if include_static_loads { u_dir_raw } else { [0.0; 3] };
                    let inv_half_h = 2.0 / self.cell_m[a];
                    for c in 0..3 {
                        du[a][c] = (u_dir[c] - u[s][im][c]) * inv_half_h;
                    }
                    if let Some(vel) = v {
                        for c in 0..3 {
                            dv[a][c] = -vel[s][im][c] * inv_half_h;
                        }
                    }
                }
            }
        }

        // Raw Voigt strains from known gradients: [exx, eyy, ezz, gyz, gxz, gxy]
        let mut e = [
            du[0][0],
            du[1][1],
            du[2][2],
            du[1][2] + du[2][1],
            du[0][2] + du[2][0],
            du[0][1] + du[1][0],
        ];
        let mut edot = [
            dv[0][0],
            dv[1][1],
            dv[2][2],
            dv[1][2] + dv[2][1],
            dv[0][2] + dv[2][0],
            dv[0][1] + dv[1][0],
        ];
        let omega = [
            0.5 * (du[2][1] - du[1][2]),
            0.5 * (du[2][0] - du[0][2]),
            0.5 * (du[1][0] - du[0][1]),
        ];

        // Apply exact variational Schur free-surface elimination on boundary edge nodes:
        match q.boundary {
            LebedevStressBoundary::Full3D => {}
            LebedevStressBoundary::FreeOneAxis(miss_a) => {
                // Unknown Voigt indices containing derivative along `miss_a`:
                // x -> [0, 5, 4], y -> [1, 5, 3], z -> [2, 4, 3].
                let (u_idx, k_idx): ([usize; 3], [usize; 3]) = match miss_a {
                    0 => ([0, 5, 4], [1, 2, 3]),
                    1 => ([1, 5, 3], [0, 2, 4]),
                    _ => ([2, 4, 3], [0, 1, 5]),
                };
                let mut cuu = [[0.0_f64; 3]; 3];
                let mut rhs = [0.0_f64; 3];
                for r in 0..3 {
                    let ri = u_idx[r];
                    rhs[r] = -p_in[ri];
                    for c in 0..3 {
                        cuu[r][c] = q.c_eff[ri][u_idx[c]];
                        rhs[r] -= q.c_eff[ri][k_idx[c]] * e[k_idx[c]];
                    }
                }
                let e_u = solve_nxn(cuu, rhs);
                for r in 0..3 {
                    e[u_idx[r]] = e_u[r];
                }
                if q.has_viscosity && v.is_some() {
                    let mut euu = [[0.0_f64; 3]; 3];
                    let mut vrhs = [0.0_f64; 3];
                    for r in 0..3 {
                        let ri = u_idx[r];
                        for c in 0..3 {
                            euu[r][c] = q.eta_eff[ri][u_idx[c]];
                            vrhs[r] -= q.eta_eff[ri][k_idx[c]] * edot[k_idx[c]];
                        }
                    }
                    let ed_u = solve_nxn(euu, vrhs);
                    for r in 0..3 {
                        edot[u_idx[r]] = ed_u[r];
                    }
                }
            }
            LebedevStressBoundary::FreeTwoAxes(known_a) => {
                // Only normal strain e[known_a] is kinematically constrained; eliminate the 5 other Voigt strains!
                let mut u_idx = [0usize; 5];
                let mut k = 0;
                for idx in 0..6 {
                    if idx != known_a {
                        u_idx[k] = idx;
                        k += 1;
                    }
                }
                let mut cuu = [[0.0_f64; 5]; 5];
                let mut rhs = [0.0_f64; 5];
                for r in 0..5 {
                    let ri = u_idx[r];
                    rhs[r] = -p_in[ri] - q.c_eff[ri][known_a] * e[known_a];
                    for c in 0..5 {
                        cuu[r][c] = q.c_eff[ri][u_idx[c]];
                    }
                }
                let e_u = solve_nxn(cuu, rhs);
                for r in 0..5 {
                    e[u_idx[r]] = e_u[r];
                }
                if q.has_viscosity && v.is_some() {
                    let mut euu = [[0.0_f64; 5]; 5];
                    let mut vrhs = [0.0_f64; 5];
                    for r in 0..5 {
                        let ri = u_idx[r];
                        vrhs[r] = -q.eta_eff[ri][known_a] * edot[known_a];
                        for c in 0..5 {
                            euu[r][c] = q.eta_eff[ri][u_idx[c]];
                        }
                    }
                    let ed_u = solve_nxn(euu, vrhs);
                    for r in 0..5 {
                        edot[u_idx[r]] = ed_u[r];
                    }
                }
            }
        }

        // Compute collocated total stress sigma = C_eff e + eta_eff edot + p_in.
        let mut sig = p_in;
        for i in 0..6 {
            let mut s = 0.0;
            for j in 0..6 {
                s += q.c_eff[i][j] * e[j];
            }
            if q.has_viscosity && v.is_some() {
                for j in 0..6 {
                    s += q.eta_eff[i][j] * edot[j];
                }
            }
            sig[i] += s;
        }
        (e, omega, sig, s_rot_in)
    }

    /// Evaluate exact discrete forces `F = -dU/du`, elastic energy `E_el`, and magnetoelastic energy `E_mel`
    /// (plus `H_mel` on every mechanical cell when `h_mel_out` is `Some`).
    #[allow(clippy::too_many_arguments)]
    pub fn evaluate_forces_and_energies(
        &self,
        u: &[Vec<[f64; 3]>; 4],
        v: Option<&[Vec<[f64; 3]>; 4]>,
        m_mech: Option<&[[f64; 3]]>,
        ani_mech: Option<&[CellMagneticAnisotropy]>,
        cell_drive_stress: Option<&[[f64; 6]]>,
        include_static_loads: bool,
        f_out: Option<&mut [Vec<[f64; 3]>; 4]>,
        h_mel_out: Option<&mut Vec<[f64; 3]>>,
    ) -> (f64, f64) {
        let (elastic, mel, _) = self.evaluate_with_load_potential(
            u, v, m_mech, ani_mech, cell_drive_stress, include_static_loads, f_out, h_mel_out, false,
        );
        (elastic, mel)
    }

    /// The last value is the signed load potential on the same quadrature
    /// as the elastic energy, optionally evaluated during static relaxation.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn evaluate_with_load_potential(
        &self,
        u: &[Vec<[f64; 3]>; 4],
        v: Option<&[Vec<[f64; 3]>; 4]>,
        m_mech: Option<&[[f64; 3]]>,
        ani_mech: Option<&[CellMagneticAnisotropy]>,
        cell_drive_stress: Option<&[[f64; 6]]>,
        include_static_loads: bool,
        mut f_out: Option<&mut [Vec<[f64; 3]>; 4]>,
        mut h_mel_out: Option<&mut Vec<[f64; 3]>>,
        compute_work: bool,
    ) -> (f64, f64, f64) {
        if let Some(ref mut f) = f_out {
            for s in 0..4 {
                f[s].resize(self.disp_nodes[s].len(), [0.0; 3]);
                for (i, node) in self.disp_nodes[s].iter().enumerate() {
                    f[s][i] = if include_static_loads && node.active {
                        node.static_force
                    } else {
                        [0.0; 3]
                    };
                }
            }
        }
        if let Some(ref mut h) = h_mel_out {
            h.resize(self.nx * self.ny * self.nz, [0.0; 3]);
            h.fill([0.0; 3]);
        }

        let mut e_el_total = 0.0_f64;
        let mut e_mel_total = 0.0_f64;
        let load = if include_static_loads {
            self.prescribed_stress_load
        } else {
            [0.0; 6]
        };

        let mut potential = 0.0;
        let stress_work = compute_work && include_static_loads
            && (cell_drive_stress.is_some() || load.iter().any(|&s| s != 0.0));
        if compute_work && include_static_loads && self.has_body_force {
            for (nodes, values) in self.disp_nodes.iter().zip(u) {
                for (node, displacement) in nodes.iter().zip(values).filter(|(n, _)| n.active) {
                    for a in 0..3 {
                        if !node.dirichlet_mask[a] {
                            potential -= node.static_force[a] * displacement[a];
                        }
                    }
                }
            }
        }

        for q in &self.stress_nodes {
            // Compute mean eigenstress across incident cells (consistent with energy sharing `volume / n_cells`).
            let inv_n = 1.0 / (q.n_cells as f64);
            let mut p_in = [-load[0], -load[1], -load[2], -load[3], -load[4], -load[5]];
            let mut applied = p_in;
            let mut s_rot_q = [0.0_f64; 3];
            let has_m = m_mech.is_some() && ani_mech.is_some();

            // Pre-evaluate symmetric mel + drive eigenstress (static loads independent of u).
            if include_static_loads {
                for k in 0..(q.n_cells as usize) {
                    let c = q.cells[k];
                    if let Some(drv) = cell_drive_stress {
                        for a in 0..6 {
                            let drive = inv_n * drv[c][a];
                            p_in[a] += drive;
                            if stress_work {
                                applied[a] += drive;
                            }
                        }
                    }
                    if let (Some(m_arr), Some(ani_arr)) = (m_mech, ani_mech) {
                        if let Some(mat) = self.cell_material(c) {
                            if mat.is_ferromagnet && ani_arr[c].ms > 0.0 {
                                let sm = mat.symmetric_mel_stress_lab(m_arr[c]);
                                for a in 0..6 {
                                    p_in[a] += inv_n * sm[a];
                                }
                            }
                        }
                    }
                }
            }

            // First get kinematics & elastic+mel stress; add Melcher rotation on Full3D nodes.
            let (e_q, omega_q, mut sig_q, _) =
                self.eval_stress_node(q, u, v, p_in, [0.0; 3], include_static_loads);
            if has_m && q.boundary == LebedevStressBoundary::Full3D && self.include_lattice_rotation {
                let m_arr = m_mech.unwrap();
                let ani_arr = ani_mech.unwrap();
                for k in 0..(q.n_cells as usize) {
                    let c = q.cells[k];
                    if let Some(mat) = self.cell_material(c) {
                        if mat.is_ferromagnet && mat.include_lattice_rotation && ani_arr[c].ms > 0.0 {
                            let (er, sr, de_rot_dm) =
                                eval_melcher_rotational_o2(m_arr[c], omega_q, &ani_arr[c]);
                            let sr_use = if include_static_loads {
                                sr
                            } else {
                                // Pure homogeneous linear rotational stiffness K_rot(m) * omega = sr(omega) - sr(0).
                                let (_, sr0, _) =
                                    eval_melcher_rotational_o2(m_arr[c], [0.0; 3], &ani_arr[c]);
                                [sr[0] - sr0[0], sr[1] - sr0[1], sr[2] - sr0[2]]
                            };
                            e_mel_total += q.volume * inv_n * er;
                            for r in 0..3 {
                                s_rot_q[r] += inv_n * sr_use[r];
                            }
                            if let Some(ref mut h) = h_mel_out {
                                let factor = -(q.volume * inv_n) / (self.vc * MU0 * ani_arr[c].ms);
                                for a in 0..3 {
                                    h[c][a] += factor * de_rot_dm[a];
                                }
                            }
                        }
                    }
                }
            }

            // Elastic strain energy 0.5 * V_q * e_q^T C_eff e_q
            let mut qe = 0.0;
            for i in 0..6 {
                let mut ce_i = 0.0;
                for j in 0..6 {
                    ce_i += q.c_eff[i][j] * e_q[j];
                }
                qe += e_q[i] * ce_i;
            }
            e_el_total += 0.5 * q.volume * qe;
            if stress_work {
                potential += q.volume * applied.iter().zip(&e_q).map(|(p, e)| p * e).sum::<f64>();
            }

            // Symmetric mel energy and H_mel accumulation (exact derivative of U_mel!)
            if let (Some(m_arr), Some(ani_arr)) = (m_mech, ani_mech) {
                for k in 0..(q.n_cells as usize) {
                    let c = q.cells[k];
                    if let Some(mat) = self.cell_material(c) {
                        if mat.is_ferromagnet && ani_arr[c].ms > 0.0 {
                            let (es, _, de_dm) = mat.eval_symmetric_mel(m_arr[c], e_q);
                            e_mel_total += q.volume * inv_n * es;
                            if let Some(ref mut h) = h_mel_out {
                                let factor = -(q.volume * inv_n) / (self.vc * MU0 * ani_arr[c].ms);
                                for a in 0..3 {
                                    h[c][a] += factor * de_dm[a];
                                }
                            }
                        }
                    }
                }
            }

            // Adjoint nodal force assembly: F = -B^T (V_q * sigma_full)
            // Cauchy stress tensor `S[comp][axis]` where `dE = V_q * sum_{comp, axis} S[comp][axis] * d(du[axis][comp])`
            // Wait: e_xx = du[0][0], gamma_xy = du[0][1] + du[1][0], omega_xy = 0.5*(du[1][0] - du[0][1])!
            // Therefore:
            //   dE / d(du[0][1]) = V_q * (sig_xy - s_rot_xy), dE / d(du[1][0]) = V_q * (sig_xy + s_rot_xy)
            //   dE / d(du[0][2]) = V_q * (sig_xz - s_rot_xz), dE / d(du[2][0]) = V_q * (sig_xz + s_rot_xz)
            //   dE / d(du[1][2]) = V_q * (sig_yz - s_rot_yz), dE / d(du[2][1]) = V_q * (sig_yz + s_rot_yz)
            if let Some(ref mut f) = f_out {
                // Zero out eliminated stress components on boundary nodes (already zero to ~1e-15).
                if let LebedevStressBoundary::FreeOneAxis(miss_a) = q.boundary {
                    match miss_a {
                        0 => { sig_q[0] = 0.0; sig_q[5] = 0.0; sig_q[4] = 0.0; }
                        1 => { sig_q[1] = 0.0; sig_q[5] = 0.0; sig_q[3] = 0.0; }
                        _ => { sig_q[2] = 0.0; sig_q[4] = 0.0; sig_q[3] = 0.0; }
                    }
                } else if let LebedevStressBoundary::FreeTwoAxes(known_a) = q.boundary {
                    for idx in 0..6 {
                        if idx != known_a {
                            sig_q[idx] = 0.0;
                        }
                    }
                }
                let s_mat = [
                    // axis = 0 (d/dx) acting on u_x, u_y, u_z:
                    [sig_q[0], sig_q[5] - s_rot_q[2], sig_q[4] - s_rot_q[1]],
                    // axis = 1 (d/dy) acting on u_x, u_y, u_z:
                    [sig_q[5] + s_rot_q[2], sig_q[1], sig_q[3] - s_rot_q[0]],
                    // axis = 2 (d/dz) acting on u_x, u_y, u_z:
                    [sig_q[4] + s_rot_q[1], sig_q[3] + s_rot_q[0], sig_q[2]],
                ];
                for a in 0..3 {
                    let im = q.disp_minus[a];
                    let ip = q.disp_plus[a];
                    let s = q.disp_subgrid[a] as usize;
                    if im != usize::MAX && ip != usize::MAX {
                        let w = q.volume / self.cell_m[a];
                        for c in 0..3 {
                            let val = w * s_mat[a][c];
                            f[s][im][c] += val;
                            f[s][ip][c] -= val;
                        }
                    } else if im == usize::MAX && ip != usize::MAX && q.dirichlet_face_minus[a].is_some() {
                        let w = 2.0 * q.volume / self.cell_m[a];
                        for c in 0..3 {
                            f[s][ip][c] -= w * s_mat[a][c];
                        }
                    } else if ip == usize::MAX && im != usize::MAX && q.dirichlet_face_plus[a].is_some() {
                        let w = 2.0 * q.volume / self.cell_m[a];
                        for c in 0..3 {
                            f[s][im][c] += w * s_mat[a][c];
                        }
                    }
                }
            }
        }

        // Zero forces on Dirichlet/inactive DOFs.
        if let Some(ref mut f) = f_out {
            for s in 0..4 {
                for (i, node) in self.disp_nodes[s].iter().enumerate() {
                    if !node.active {
                        f[s][i] = [0.0; 3];
                    } else {
                        for a in 0..3 {
                            if node.dirichlet_mask[a] {
                                f[s][i][a] = 0.0;
                            }
                        }
                    }
                }
            }
        }

        (e_el_total, e_mel_total, potential)
    }

    pub fn kinetic_energy(&self, v: &[Vec<[f64; 3]>; 4]) -> f64 {
        let mut ek = 0.0;
        for s in 0..4 {
            for (i, node) in self.disp_nodes[s].iter().enumerate() {
                if node.active {
                    let vi = v[s][i];
                    ek += 0.5 * node.mass * (vi[0] * vi[0] + vi[1] * vi[1] + vi[2] * vi[2]);
                }
            }
        }
        ek
    }

    /// Execute one symplectic Velocity-Verlet substep on the 4-subgrid Lebedev state.
    #[allow(clippy::too_many_arguments)]
    pub fn step_verlet_substep(
        &self,
        state: &mut Lebedev4State,
        m_start: Option<&[[f64; 3]]>,
        m_end: Option<&[[f64; 3]]>,
        ani_mech: Option<&[CellMagneticAnisotropy]>,
        cell_drive_start: Option<&[[f64; 6]]>,
        cell_drive_end: Option<&[[f64; 6]]>,
        dt: f64,
    ) {
        if dt <= 0.0 {
            return;
        }
        if !state.forces_valid {
            let mut fc = std::mem::take(&mut state.f_cache);
            let _ = self.evaluate_forces_and_energies(
                &state.u,
                Some(&state.v),
                m_start,
                ani_mech,
                cell_drive_start,
                true,
                Some(&mut fc),
                None,
            );
            state.f_cache = fc;
            state.forces_valid = true;
        }
        let half_dt = 0.5 * dt;
        // Half-kick 1 + full Drift
        for s in 0..4 {
            for (i, node) in self.disp_nodes[s].iter().enumerate() {
                if !node.active {
                    continue;
                }
                let c_half = 0.25 * node.rayleigh_damping * dt;
                for a in 0..3 {
                    if node.dirichlet_mask[a] {
                        state.u[s][i][a] = node.dirichlet_value[a];
                        state.v[s][i][a] = 0.0;
                    } else {
                        let vh = ((1.0 - c_half) * state.v[s][i][a]
                            + (half_dt / node.mass) * state.f_cache[s][i][a])
                            / (1.0 + c_half);
                        state.v[s][i][a] = vh;
                        state.u[s][i][a] += dt * vh;
                    }
                }
            }
        }
        // Re-evaluate forces at t + dt
        let mut fc = std::mem::take(&mut state.f_cache);
        let _ = self.evaluate_forces_and_energies(
            &state.u,
            Some(&state.v),
            m_end.or(m_start),
            ani_mech,
            cell_drive_end.or(cell_drive_start),
            true,
            Some(&mut fc),
            None,
        );
        state.f_cache = fc;
        state.forces_valid = true;
        // Half-kick 2
        for s in 0..4 {
            for (i, node) in self.disp_nodes[s].iter().enumerate() {
                if !node.active {
                    continue;
                }
                let c_half = 0.25 * node.rayleigh_damping * dt;
                for a in 0..3 {
                    if !node.dirichlet_mask[a] {
                        state.v[s][i][a] = ((1.0 - c_half) * state.v[s][i][a]
                            + (half_dt / node.mass) * state.f_cache[s][i][a])
                            / (1.0 + c_half);
                    }
                }
            }
        }
    }

    /// Solve quasistatic equilibrium `K_Leb4 u = f` via nullspace-projected Jacobi-PCG.
    pub fn solve_quasistatic(
        &self,
        state: &mut Lebedev4State,
        m_mech: Option<&[[f64; 3]]>,
        ani_mech: Option<&[CellMagneticAnisotropy]>,
        cell_drive_stress: Option<&[[f64; 6]]>,
        rtol: f64,
        max_iters: usize,
    ) -> Result<f64, EngineError> {
        state.enforce_dirichlet(self);
        // Zero-velocity static RHS `b = F(u_dir)` and linear matvec `A p = -F_hom(p)`.
        let mut u_zero = Lebedev4State::zeros(self);
        u_zero.enforce_dirichlet(self);
        let mut rhs: [Vec<[f64; 3]>; 4] =
            std::array::from_fn(|s| vec![[0.0; 3]; self.disp_nodes[s].len()]);
        self.evaluate_forces_and_energies(
            &u_zero.u,
            None,
            m_mech,
            ani_mech,
            cell_drive_stress,
            true,
            Some(&mut rhs),
            None,
        );

        // Compute diagonal preconditioner and free-DOF count.
        let mut diag: [Vec<[f64; 3]>; 4] =
            std::array::from_fn(|s| vec![[0.0; 3]; self.disp_nodes[s].len()]);
        let mut diag_max = 0.0_f64;
        for q in &self.stress_nodes {
            for a in 0..3 {
                let im = q.disp_minus[a];
                let ip = q.disp_plus[a];
                let s = q.disp_subgrid[a] as usize;
                let c_diag = match a {
                    0 => [q.c_eff[0][0], q.c_eff[5][5], q.c_eff[4][4]],
                    1 => [q.c_eff[5][5], q.c_eff[1][1], q.c_eff[3][3]],
                    _ => [q.c_eff[4][4], q.c_eff[3][3], q.c_eff[2][2]],
                };
                if im != usize::MAX && ip != usize::MAX {
                    let w = q.volume / (self.cell_m[a] * self.cell_m[a]);
                    for c in 0..3 {
                        diag[s][im][c] += w * c_diag[c];
                        diag[s][ip][c] += w * c_diag[c];
                    }
                } else if im == usize::MAX && ip != usize::MAX && q.dirichlet_face_minus[a].is_some() {
                    let w = 4.0 * q.volume / (self.cell_m[a] * self.cell_m[a]);
                    for c in 0..3 {
                        diag[s][ip][c] += w * c_diag[c];
                    }
                } else if ip == usize::MAX && im != usize::MAX && q.dirichlet_face_plus[a].is_some() {
                    let w = 4.0 * q.volume / (self.cell_m[a] * self.cell_m[a]);
                    for c in 0..3 {
                        diag[s][im][c] += w * c_diag[c];
                    }
                }
            }
        }
        for s in 0..4 {
            for d in &mut diag[s] {
                for a in 0..3 {
                    diag_max = diag_max.max(d[a]);
                    if d[a] <= 1.0e-30 {
                        d[a] = 1.0;
                    }
                }
            }
        }
        diag_max = diag_max.max(1.0);

        let dot4 = |a: &[Vec<[f64; 3]>; 4], b: &[Vec<[f64; 3]>; 4]| -> f64 {
            let mut s_val = 0.0;
            for s in 0..4 {
                for i in 0..a[s].len() {
                    s_val += a[s][i][0] * b[s][i][0]
                        + a[s][i][1] * b[s][i][1]
                        + a[s][i][2] * b[s][i][2];
                }
            }
            s_val
        };
        let apply_k_raw = |p_in: &[Vec<[f64; 3]>; 4], out: &mut [Vec<[f64; 3]>; 4]| {
            self.evaluate_forces_and_energies(
                p_in,
                None,
                m_mech,
                ani_mech,
                None,
                false,
                Some(out),
                None,
            );
            for s in 0..4 {
                for v in &mut out[s] {
                    v[0] = -v[0];
                    v[1] = -v[1];
                    v[2] = -v[2];
                }
            }
        };

        // Self-verified per-subgrid RBM nullspace basis: test candidate translations & rotations
        // per subgrid `s in 0..4` (zeroed on Dirichlet DOFs) and keep ONLY exact zero-energy modes
        // with `||K v|| <= 1e-10 * diag_max * ||v||`!
        let mut cm = [0.0; 3];
        let mut m_tot = 0.0;
        for s in 0..4 {
            for n in &self.disp_nodes[s] {
                if n.active {
                    for a in 0..3 {
                        cm[a] += n.mass * n.pos[a];
                    }
                    m_tot += n.mass;
                }
            }
        }
        if m_tot > 0.0 {
            for a in 0..3 {
                cm[a] /= m_tot;
            }
        }
        let mut rbm_modes: Vec<[Vec<[f64; 3]>; 4]> = Vec::new();
        let mut kv_tmp: [Vec<[f64; 3]>; 4] =
            std::array::from_fn(|s| vec![[0.0; 3]; self.disp_nodes[s].len()]);
        // Test global 6 RBMs first, then per-subgrid 3 translations + 3 rotations!
        for sub_sel in 0..5 {
            for mode in 0..6 {
                let mut v_mode: [Vec<[f64; 3]>; 4] =
                    std::array::from_fn(|s| vec![[0.0; 3]; self.disp_nodes[s].len()]);
                for s in 0..4 {
                    if sub_sel > 0 && (sub_sel - 1) != s {
                        continue;
                    }
                    for (i, n) in self.disp_nodes[s].iter().enumerate() {
                        if !n.active {
                            continue;
                        }
                        let r = [n.pos[0] - cm[0], n.pos[1] - cm[1], n.pos[2] - cm[2]];
                        let cand = match mode {
                            0 => [1.0, 0.0, 0.0],
                            1 => [0.0, 1.0, 0.0],
                            2 => [0.0, 0.0, 1.0],
                            3 => [0.0, -r[2], r[1]],
                            4 => [r[2], 0.0, -r[0]],
                            _ => [-r[1], r[0], 0.0],
                        };
                        for a in 0..3 {
                            if !n.dirichlet_mask[a] {
                                v_mode[s][i][a] = cand[a];
                            }
                        }
                    }
                }
                for prev in &rbm_modes {
                    let d = dot4(&v_mode, prev);
                    for s in 0..4 {
                        for i in 0..v_mode[s].len() {
                            for a in 0..3 {
                                v_mode[s][i][a] -= d * prev[s][i][a];
                            }
                        }
                    }
                }
                let norm = dot4(&v_mode, &v_mode).sqrt();
                if norm <= 1.0e-14 {
                    continue;
                }
                for s in 0..4 {
                    for x in &mut v_mode[s] {
                        for a in 0..3 {
                            x[a] /= norm;
                        }
                    }
                }
                apply_k_raw(&v_mode, &mut kv_tmp);
                let kv_norm = dot4(&kv_tmp, &kv_tmp).sqrt();
                if kv_norm <= 1.0e-10 * diag_max {
                    rbm_modes.push(v_mode);
                }
            }
        }

        let project = |x: &mut [Vec<[f64; 3]>; 4]| {
            for mode in &rbm_modes {
                let d = dot4(x, mode);
                for s in 0..4 {
                    for i in 0..x[s].len() {
                        for a in 0..3 {
                            x[s][i][a] -= d * mode[s][i][a];
                        }
                    }
                }
            }
        };

        project(&mut rhs);
        let rhs_norm = dot4(&rhs, &rhs).sqrt();
        if rhs_norm <= 1.0e-30 {
            state.u = u_zero.u;
            for s in 0..4 {
                state.v[s].fill([0.0; 3]);
            }
            state.forces_valid = false;
            return Ok(0.0);
        }

        let mut x: [Vec<[f64; 3]>; 4] = std::array::from_fn(|s| {
            self.disp_nodes[s]
                .iter()
                .enumerate()
                .map(|(i, n)| {
                    if !n.active {
                        [0.0; 3]
                    } else {
                        [
                            if n.dirichlet_mask[0] { 0.0 } else { state.u[s][i][0] },
                            if n.dirichlet_mask[1] { 0.0 } else { state.u[s][i][1] },
                            if n.dirichlet_mask[2] { 0.0 } else { state.u[s][i][2] },
                        ]
                    }
                })
                .collect()
        });
        project(&mut x);
        let mut ax: [Vec<[f64; 3]>; 4] =
            std::array::from_fn(|s| vec![[0.0; 3]; self.disp_nodes[s].len()]);
        let apply_k = |p_in: &[Vec<[f64; 3]>; 4], out: &mut [Vec<[f64; 3]>; 4]| {
            apply_k_raw(p_in, out);
            project(out);
        };

        apply_k(&x, &mut ax);
        let mut r: [Vec<[f64; 3]>; 4] = std::array::from_fn(|s| {
            (0..rhs[s].len())
                .map(|i| [rhs[s][i][0] - ax[s][i][0], rhs[s][i][1] - ax[s][i][1], rhs[s][i][2] - ax[s][i][2]])
                .collect()
        });
        let mut z = std::array::from_fn(|s| {
            (0..r[s].len())
                .map(|i| [r[s][i][0] / diag[s][i][0], r[s][i][1] / diag[s][i][1], r[s][i][2] / diag[s][i][2]])
                .collect::<Vec<_>>()
        });
        project(&mut z);
        let mut p = z.clone();
        let mut rz = dot4(&r, &z);
        let mut res_norm = dot4(&r, &r).sqrt();
        let tol = rtol * rhs_norm;

        for _ in 0..max_iters {
            if res_norm <= tol {
                break;
            }
            apply_k(&p, &mut ax);
            let pap = dot4(&p, &ax);
            let p_sq = dot4(&p, &p);
            if !pap.is_finite() || pap <= 1.0e-30 * p_sq * diag_max {
                break;
            }
            let alpha = rz / pap;
            for s in 0..4 {
                for i in 0..x[s].len() {
                    for a in 0..3 {
                        x[s][i][a] += alpha * p[s][i][a];
                        r[s][i][a] -= alpha * ax[s][i][a];
                    }
                }
            }
            res_norm = dot4(&r, &r).sqrt();
            if res_norm <= tol {
                break;
            }
            for s in 0..4 {
                for i in 0..r[s].len() {
                    for a in 0..3 {
                        z[s][i][a] = r[s][i][a] / diag[s][i][a];
                    }
                }
            }
            project(&mut z);
            let rz_new = dot4(&r, &z);
            let beta = rz_new / rz.max(1.0e-300);
            for s in 0..4 {
                for i in 0..p[s].len() {
                    for a in 0..3 {
                        p[s][i][a] = z[s][i][a] + beta * p[s][i][a];
                    }
                }
            }
            rz = rz_new;
        }

        project(&mut x);
        for s in 0..4 {
            for (i, n) in self.disp_nodes[s].iter().enumerate() {
                if !n.active {
                    state.u[s][i] = [0.0; 3];
                } else {
                    for a in 0..3 {
                        state.u[s][i][a] = if n.dirichlet_mask[a] {
                            u_zero.u[s][i][a]
                        } else {
                            x[s][i][a]
                        };
                    }
                }
            }
            state.v[s].fill([0.0; 3]);
        }
        state.forces_valid = false;
        Ok(res_norm / rhs_norm)
    }

    /// Compute dimensionless Hermite corrector error norm `eta_u` across all 4 Lebedev displacement subgrids.
    pub fn compute_hermite_eta_u(
        u_ref: &[Vec<[f64; 3]>; 4],
        u_pred: &[Vec<[f64; 3]>; 4],
        u_corr: &[Vec<[f64; 3]>; 4],
        atol_u: f64,
        rtol_u: f64,
    ) -> f64 {
        let mut max_err = 0.0_f64;
        for s in 0..4 {
            for ((r, p), c) in u_ref[s].iter().zip(&u_pred[s]).zip(&u_corr[s]) {
                for a in 0..3 {
                    let scale = atol_u + rtol_u * r[a].abs().max(c[a].abs());
                    max_err = max_err.max((c[a] - p[a]).abs() / scale);
                }
            }
        }
        max_err
    }

    /// Reconstruct cell-centered `(u, u_dot, eps_tensor, sigma_tensor, eden_el, eden_mel, eden_kin_el, omega_rot, sigma_rot)`
    /// directly from the 4-subgrid Lebedev state.
    pub fn reconstruct_cell_fields(
        &self,
        state: &Lebedev4State,
        m_mech: Option<&[[f64; 3]]>,
        ani_mech: Option<&[CellMagneticAnisotropy]>,
        cell_drive_stress: Option<&[[f64; 6]]>,
    ) -> (
        Vec<[f64; 3]>,
        Vec<[f64; 3]>,
        Vec<[f64; 6]>,
        Vec<[f64; 6]>,
        Vec<f64>,
        Vec<f64>,
        Vec<f64>,
        Vec<[f64; 3]>,
        Vec<[f64; 3]>,
    ) {
        let nc = self.nx * self.ny * self.nz;
        let mut u_cell = vec![[0.0; 3]; nc];
        let mut v_cell = vec![[0.0; 3]; nc];
        let mut eps_tensor = vec![[0.0; 6]; nc];
        let mut sig_tensor = vec![[0.0; 6]; nc];
        let mut eden_el = vec![0.0; nc];
        let mut eden_mel = vec![0.0; nc];
        let mut eden_kin = vec![0.0; nc];
        let mut omega_rot = vec![[0.0; 3]; nc];
        let mut sigma_rot = vec![[0.0; 3]; nc];

        for c in 0..nc {
            let s_idx = self.cell_center_stress_idx[c];
            if s_idx == usize::MAX {
                continue;
            }
            let Some(mat) = self.cell_material(c) else {
                continue;
            };
            let q = &self.stress_nodes[s_idx];
            // Average displacement & velocity from the 6 face neighbors of cell c
            let mut u_sum = [0.0; 3];
            let mut v_sum = [0.0; 3];
            let mut cnt = 0.0;
            for a in 0..3 {
                let s = q.disp_subgrid[a] as usize;
                for &idx in &[q.disp_minus[a], q.disp_plus[a]] {
                    if idx != usize::MAX {
                        for k in 0..3 {
                            u_sum[k] += state.u[s][idx][k];
                            v_sum[k] += state.v[s][idx][k];
                        }
                        cnt += 1.0;
                    }
                }
            }
            if cnt > 0.0 {
                for k in 0..3 {
                    u_cell[c][k] = u_sum[k] / cnt;
                    v_cell[c][k] = v_sum[k] / cnt;
                }
            }
            let mut p_in = [
                -self.prescribed_stress_load[0],
                -self.prescribed_stress_load[1],
                -self.prescribed_stress_load[2],
                -self.prescribed_stress_load[3],
                -self.prescribed_stress_load[4],
                -self.prescribed_stress_load[5],
            ];
            if let Some(drv) = cell_drive_stress {
                for a in 0..6 {
                    p_in[a] += drv[c][a];
                }
            }
            if let (Some(m_arr), Some(ani_arr)) = (m_mech, ani_mech) {
                if mat.is_ferromagnet && ani_arr[c].ms > 0.0 {
                    let sm = mat.symmetric_mel_stress_lab(m_arr[c]);
                    for a in 0..6 {
                        p_in[a] += sm[a];
                    }
                }
            }
            let (e_q, o_q, sig_q, _) =
                self.eval_stress_node(q, &state.u, Some(&state.v), p_in, [0.0; 3], true);
            eps_tensor[c] = [e_q[0], e_q[1], e_q[2], 0.5 * e_q[3], 0.5 * e_q[4], 0.5 * e_q[5]];
            sig_tensor[c] = sig_q;
            omega_rot[c] = o_q;
            let mut ed = 0.0;
            for i in 0..6 {
                let mut s = 0.0;
                for j in 0..6 {
                    s += q.c_eff[i][j] * e_q[j];
                }
                ed += e_q[i] * s;
            }
            eden_el[c] = 0.5 * ed;
            let vc_v = v_cell[c];
            eden_kin[c] = 0.5 * mat.density * (vc_v[0] * vc_v[0] + vc_v[1] * vc_v[1] + vc_v[2] * vc_v[2]);
            if let (Some(m_arr), Some(ani_arr)) = (m_mech, ani_mech) {
                if mat.is_ferromagnet && ani_arr[c].ms > 0.0 {
                    let (es, _, _) = mat.eval_symmetric_mel(m_arr[c], e_q);
                    let mut er = 0.0;
                    if mat.include_lattice_rotation && self.include_lattice_rotation {
                        let (e_r, sr, _) = eval_melcher_rotational_o2(m_arr[c], o_q, &ani_arr[c]);
                        er = e_r;
                        sigma_rot[c] = sr;
                    }
                    eden_mel[c] = es + er;
                }
            }
        }
        (
            u_cell,
            v_cell,
            eps_tensor,
            sig_tensor,
            eden_el,
            eden_mel,
            eden_kin,
            omega_rot,
            sigma_rot,
        )
    }
}
