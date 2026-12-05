//! Variable-`dz` multilayer FDM Tier-2 3D coupled `(Phi, mu_s)` Valet-Fert solver.
//!
//! Solves the steady 3D drift-diffusion + Hall/SHE/ISHE + MixingConductance +
//! SML reservoir + Broken-H1 Robin tunnel barrier finite-volume system on stacks
//! whose metallic and ferromagnetic layers may have distinct cell thicknesses
//! `dz` and arbitrary lateral masks, using Schur-harmonic normal fluxes,
//! flux-matched transverse weights, explicit CSR assembly, and restarted GMRES
//! preconditioned by a vertical-column 4x4 block-tridiagonal Thomas solver.

use std::collections::{BTreeMap, BTreeSet};

use fullmag_ir::{
    ResolvedFdmMultilayerTier2CellMaterialIR, ResolvedFdmMultilayerTier2MixingInterfaceIR,
    ResolvedFdmMultilayerTier2SpinTransportIR, ResolvedFdmMultilayerTier2TunnelInterfaceIR,
    ResolvedFemTier2TunnelSpinCouplingIR,
};

use crate::fdm::cpu::transport::coupled_block_linear::{
    inverse4, multiply4, norm, restarted_gmres_into, Block4, BlockLinePreconditioner,
    BlockLineScratch, BlockLineSystem, GmresWorkspace,
};
use crate::fdm::shared::types::{EngineError, Result};

const HBAR_J_S: f64 = 1.054_571_817e-34;
const ELEMENTARY_CHARGE_C: f64 = 1.602_176_634e-19;
const SMALL_DENOM: f64 = 1.0e-30;

type Tensor4 = [[Block4; 3]; 3];

#[derive(Debug, Clone, PartialEq)]
pub struct MultilayerTier2InterfaceObs {
    pub id: String,
    pub charge_current_a: f64,
    pub incoming_longitudinal_a: [f64; 3],
    pub backflow_longitudinal_a: [f64; 3],
    pub absorbed_transverse_a: [f64; 3],
    pub normal_to_reservoir_a: [f64; 3],
    pub ferromagnet_to_reservoir_a: [f64; 3],
    pub reservoir_to_lattice_a: [f64; 3],
    pub from_side_outgoing_a: [f64; 3],
    pub to_side_transmitted_a: [f64; 3],
    pub sml_surface_power_w: f64,
    pub onsager_matrix_asymmetry: f64,
    pub flux_balance_abs_error_a: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MultilayerTier2Telemetry {
    pub linear_iterations: usize,
    pub relative_residual: f64,
    pub max_onsager_asymmetry: f64,
    pub max_sml_flux_balance_err_a: f64,
    pub total_sml_power_w: f64,
    pub total_charge_current_a: f64,
    pub max_torque_per_s: f64,
    pub torque_balance_rel_error: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MultilayerTier2Solution {
    /// Per-tier2-layer scalar potential `[V]`, indexed `layer_idx -> cell_id`.
    pub potential_v_per_layer: Vec<Vec<f64>>,
    /// Per-tier2-layer spin accumulation `[V]`, indexed `layer_idx -> cell_id`.
    pub mu_s_v_per_layer: Vec<Vec<[f64; 3]>>,
    /// Per-magnetic-layer Gilbert torque `[1/s]` ready for LLG single-Gilbert conversion.
    pub magnetic_layer_torque_g_per_s: Vec<Vec<[f64; 3]>>,
    pub interface_observations: Vec<MultilayerTier2InterfaceObs>,
    pub telemetry: MultilayerTier2Telemetry,
}

#[derive(Debug, Clone, Copy)]
struct StencilTerm {
    dof: usize,
    weight: f64,
}

#[derive(Debug, Clone, Default)]
struct DerivStencil {
    /// Terms for components; when empty/uniform across components we store per-comp or charge vs spin.
    terms_charge: [Option<StencilTerm>; 2],
    const_charge: f64,
    terms_spin: [Option<StencilTerm>; 2],
}

#[derive(Debug, Clone)]
struct BulkFace {
    left_dof: usize,
    right_dof: usize,
    axis: usize,
    area_m2: f64,
    half_left_m: f64,
    half_right_m: f64,
    left_trans_derivs: [DerivStencil; 3],
    right_trans_derivs: [DerivStencil; 3],
}

#[derive(Debug, Clone)]
struct TransparentSeam {
    minus_dofs: Vec<usize>,
    plus_dofs: Vec<usize>,
    areas_m2: Vec<f64>,
    half_minus_m: f64,
    half_plus_m: f64,
    minus_trans_derivs: Vec<[DerivStencil; 3]>,
    plus_trans_derivs: Vec<[DerivStencil; 3]>,
}

#[derive(Debug, Clone)]
struct MixingSeam {
    spec: ResolvedFdmMultilayerTier2MixingInterfaceIR,
    n_dofs: Vec<usize>,
    f_dofs: Vec<usize>,
}

#[derive(Debug, Clone)]
struct TunnelSeam {
    spec: ResolvedFdmMultilayerTier2TunnelInterfaceIR,
    minus_dofs: Vec<usize>,
    plus_dofs: Vec<usize>,
}

#[derive(Debug, Clone)]
struct BoundaryFaceEntry {
    dof: usize,
    axis: usize,
    positive_face: bool,
    area_m2: f64,
    half_thickness_m: f64,
    charge_v: Option<f64>,
    spin_mu: Option<[f64; 3]>,
    trans_derivs: [DerivStencil; 3],
}

#[derive(Debug, Clone)]
pub struct MultilayerTier2SpinTransportSolver {
    desc: ResolvedFdmMultilayerTier2SpinTransportIR,
    n_active: usize,
    n_mag_layers: usize,
    mag_layer_cell_counts: Vec<usize>,
    dof_layer_and_cell: Vec<(usize, usize)>,
    active_materials: Vec<ResolvedFdmMultilayerTier2CellMaterialIR>,
    cell_volumes_m3: Vec<f64>,
    /// Precomputed fixed CSR block graph (`n_active` block rows, `col_blocks` sorted per row).
    block_row_ptr: Vec<usize>,
    block_col_idx: Vec<usize>,
    bulk_faces: Vec<BulkFace>,
    transparent_seams: Vec<TransparentSeam>,
    mixing_seams: Vec<MixingSeam>,
    tunnel_seams: Vec<TunnelSeam>,
    boundary_faces: Vec<BoundaryFaceEntry>,
    vertical_chains: Vec<Vec<usize>>,
    v_mid_charge_dirichlet: f64,
    v_max_charge_dirichlet: f64,
    // Reusable solver buffers + warm-start state
    scalar_row_ptr: Vec<usize>,
    scalar_col_idx: Vec<usize>,
    csr_vals: Vec<f64>,
    rhs: Vec<f64>,
    solution: Vec<f64>,
    last_good_solution: Vec<f64>,
    gmres_ws: GmresWorkspace,
    line_scratch: BlockLineScratch,
}

impl MultilayerTier2SpinTransportSolver {
    pub fn new(
        desc: ResolvedFdmMultilayerTier2SpinTransportIR,
        mag_layer_cell_counts: Vec<usize>,
    ) -> Result<Self> {
        if desc.layers.is_empty() {
            return Err(EngineError::new(
                "multilayer Tier-2 solver requires at least one layer",
            ));
        }
        if !desc.gamma_e_rad_per_s_t.is_finite() || desc.gamma_e_rad_per_s_t <= 0.0 {
            return Err(EngineError::new(
                "multilayer Tier-2 solver requires positive gamma_e_rad_per_s_t",
            ));
        }
        if !desc.linear_rel_tol.is_finite()
            || desc.linear_rel_tol <= 0.0
            || desc.linear_max_iters == 0
        {
            return Err(EngineError::new(
                "multilayer Tier-2 solver requires valid linear tolerance and iteration bound",
            ));
        }
        if desc.charge_dirichlet_faces.is_empty() {
            return Err(EngineError::new(
                "multilayer Tier-2 solver requires at least one charge Dirichlet boundary face",
            ));
        }

        let mut n_active = 0usize;
        let mut dof_layer_and_cell = Vec::new();
        let mut layer_cell_to_dof = Vec::with_capacity(desc.layers.len());
        let mut active_materials = Vec::new();
        let mut cell_volumes_m3 = Vec::new();

        for (l_idx, layer) in desc.layers.iter().enumerate() {
            let expected = layer.grid_cells[0] * layer.grid_cells[1] * layer.grid_cells[2];
            if layer.active_mask.len() != expected || layer.cell_materials.len() != expected {
                return Err(EngineError::new(format!(
                    "multilayer Tier-2 layer '{}' cell vector length mismatch",
                    layer.object_id
                )));
            }
            if let Some(m_idx) = layer.magnetic_layer_index {
                let m_u = m_idx as usize;
                if m_u >= mag_layer_cell_counts.len() || mag_layer_cell_counts[m_u] != expected {
                    return Err(EngineError::new(format!(
                        "multilayer Tier-2 layer '{}' magnetic cell count mismatch",
                        layer.object_id
                    )));
                }
            }
            let vol = layer.cell_size_m[0] * layer.cell_size_m[1] * layer.cell_size_m[2];
            if !vol.is_finite() || vol <= 0.0 {
                return Err(EngineError::new(format!(
                    "multilayer Tier-2 layer '{}' has invalid cell volume",
                    layer.object_id
                )));
            }
            let mut map = vec![None; expected];
            for cid in 0..expected {
                if layer.active_mask[cid] {
                    map[cid] = Some(n_active);
                    dof_layer_and_cell.push((l_idx, cid));
                    active_materials.push(layer.cell_materials[cid]);
                    cell_volumes_m3.push(vol);
                    n_active += 1;
                }
            }
            layer_cell_to_dof.push(map);
        }
        if n_active == 0 {
            return Err(EngineError::new(
                "multilayer Tier-2 solver has zero active cells",
            ));
        }

        // Index charge Dirichlet faces for transverse derivative evaluation at lateral electrodes.
        let mut charge_bc_lookup = BTreeMap::<(usize, u32, usize, bool), f64>::new();
        let mut v_min = f64::INFINITY;
        let mut v_max = f64::NEG_INFINITY;
        for f in &desc.charge_dirichlet_faces {
            v_min = v_min.min(f.potential_v);
            v_max = v_max.max(f.potential_v);
            charge_bc_lookup.insert(
                (f.layer_index as usize, f.cell_id, f.axis as usize, f.positive_face),
                f.potential_v,
            );
        }
        let v_mid_charge_dirichlet = 0.5 * (v_min + v_max);
        let v_max_charge_dirichlet = v_max;

        let build_cell_deriv_stencils = |l_idx: usize, cid: usize| -> [DerivStencil; 3] {
            let layer = &desc.layers[l_idx];
            let [nx, ny, nz] = layer.grid_cells;
            let x = cid % nx;
            let yz = cid / nx;
            let y = yz % ny;
            let z = yz / ny;
            let coords = [x, y, z];
            let extents = [nx, ny, nz];
            let mut out = [DerivStencil::default(), DerivStencil::default(), DerivStencil::default()];
            for axis in 0..3 {
                let h = layer.cell_size_m[axis];
                let idx_of = |c: [usize; 3]| c[0] + nx * (c[1] + ny * c[2]);
                let neg_active = if coords[axis] > 0 {
                    let mut c = coords;
                    c[axis] -= 1;
                    layer_cell_to_dof[l_idx][idx_of(c)]
                } else {
                    None
                };
                let pos_active = if coords[axis] + 1 < extents[axis] {
                    let mut c = coords;
                    c[axis] += 1;
                    layer_cell_to_dof[l_idx][idx_of(c)]
                } else {
                    None
                };
                let neg_v = charge_bc_lookup
                    .get(&(l_idx, cid as u32, axis, false))
                    .copied();
                let pos_v = charge_bc_lookup
                    .get(&(l_idx, cid as u32, axis, true))
                    .copied();
                let self_dof = layer_cell_to_dof[l_idx][cid].unwrap();

                // Spin derivative along axis uses active neighbors (centered or one-sided).
                let mut st = DerivStencil::default();
                st.terms_spin = match (neg_active, pos_active) {
                    (Some(nd), Some(pd)) => [
                        Some(StencilTerm { dof: nd, weight: -0.5 / h }),
                        Some(StencilTerm { dof: pd, weight: 0.5 / h }),
                    ],
                    (None, Some(pd)) => [
                        Some(StencilTerm { dof: self_dof, weight: -1.0 / h }),
                        Some(StencilTerm { dof: pd, weight: 1.0 / h }),
                    ],
                    (Some(nd), None) => [
                        Some(StencilTerm { dof: nd, weight: -1.0 / h }),
                        Some(StencilTerm { dof: self_dof, weight: 1.0 / h }),
                    ],
                    (None, None) => [None, None],
                };
                // Charge derivative respects external Dirichlet electrode if present on that axis face.
                if neg_active.is_none() && pos_active.is_none() {
                    match (neg_v, pos_v) {
                        (Some(vn), Some(vp)) => {
                            st.const_charge = (vp - vn) / h;
                        }
                        (Some(vn), None) => {
                            st.terms_charge =
                                [Some(StencilTerm { dof: self_dof, weight: 2.0 / h }), None];
                            st.const_charge = -2.0 * vn / h;
                        }
                        (None, Some(vp)) => {
                            st.terms_charge =
                                [Some(StencilTerm { dof: self_dof, weight: -2.0 / h }), None];
                            st.const_charge = 2.0 * vp / h;
                        }
                        (None, None) => {}
                    }
                } else if neg_active.is_none() && neg_v.is_some() {
                    let vn = neg_v.unwrap();
                    st.terms_charge =
                        [Some(StencilTerm { dof: self_dof, weight: 2.0 / h }), None];
                    st.const_charge = -2.0 * vn / h;
                } else if pos_active.is_none() && pos_v.is_some() {
                    let vp = pos_v.unwrap();
                    st.terms_charge =
                        [Some(StencilTerm { dof: self_dof, weight: -2.0 / h }), None];
                    st.const_charge = 2.0 * vp / h;
                } else {
                    st.terms_charge = st.terms_spin;
                }
                out[axis] = st;
            }
            out
        };

        // Precompute per-cell derivative stencils
        let mut cell_stencils = Vec::with_capacity(n_active);
        for &(l_idx, cid) in &dof_layer_and_cell {
            cell_stencils.push(build_cell_deriv_stencils(l_idx, cid));
        }

        // Collect all bulk interior faces within each layer
        let mut bulk_faces = Vec::new();
        for (l_idx, layer) in desc.layers.iter().enumerate() {
            let [nx, ny, nz] = layer.grid_cells;
            let [dx, dy, dz] = layer.cell_size_m;
            let area_axis = [dy * dz, dx * dz, dx * dy];
            for z in 0..nz {
                for y in 0..ny {
                    for x in 0..nx {
                        let c_id = x + nx * (y + ny * z);
                        let Some(l_dof) = layer_cell_to_dof[l_idx][c_id] else {
                            continue;
                        };
                        let coords = [x, y, z];
                        let extents = [nx, ny, nz];
                        for axis in 0..3 {
                            if coords[axis] + 1 >= extents[axis] {
                                continue;
                            }
                            let mut rc = coords;
                            rc[axis] += 1;
                            let r_id = rc[0] + nx * (rc[1] + ny * rc[2]);
                            let Some(r_dof) = layer_cell_to_dof[l_idx][r_id] else {
                                continue;
                            };
                            let half = 0.5 * layer.cell_size_m[axis];
                            bulk_faces.push(BulkFace {
                                left_dof: l_dof,
                                right_dof: r_dof,
                                axis,
                                area_m2: area_axis[axis],
                                half_left_m: half,
                                half_right_m: half,
                                left_trans_derivs: cell_stencils[l_dof].clone(),
                                right_trans_derivs: cell_stencils[r_dof].clone(),
                            });
                        }
                    }
                }
            }
        }

        let mut transparent_seams = Vec::with_capacity(desc.transparent_interfaces.len());
        for iface in &desc.transparent_interfaces {
            let m_l = iface.minus_layer_index as usize;
            let p_l = iface.plus_layer_index as usize;
            let mut m_dofs = Vec::with_capacity(iface.minus_cell_ids.len());
            let mut p_dofs = Vec::with_capacity(iface.plus_cell_ids.len());
            let mut m_derivs = Vec::with_capacity(iface.minus_cell_ids.len());
            let mut p_derivs = Vec::with_capacity(iface.plus_cell_ids.len());
            for (&mc, &pc) in iface.minus_cell_ids.iter().zip(&iface.plus_cell_ids) {
                let md = layer_cell_to_dof[m_l][mc as usize]
                    .ok_or_else(|| EngineError::new("inactive minus cell on transparent seam"))?;
                let pd = layer_cell_to_dof[p_l][pc as usize]
                    .ok_or_else(|| EngineError::new("inactive plus cell on transparent seam"))?;
                m_dofs.push(md);
                p_dofs.push(pd);
                m_derivs.push(cell_stencils[md].clone());
                p_derivs.push(cell_stencils[pd].clone());
            }
            transparent_seams.push(TransparentSeam {
                minus_dofs: m_dofs,
                plus_dofs: p_dofs,
                areas_m2: iface.face_areas_m2.clone(),
                half_minus_m: 0.5 * desc.layers[m_l].cell_size_m[iface.axis as usize],
                half_plus_m: 0.5 * desc.layers[p_l].cell_size_m[iface.axis as usize],
                minus_trans_derivs: m_derivs,
                plus_trans_derivs: p_derivs,
            });
        }

        let mut mixing_seams = Vec::with_capacity(desc.mixing_interfaces.len());
        for iface in &desc.mixing_interfaces {
            let nl = iface.normal_layer_index as usize;
            let fl = iface.ferromagnet_layer_index as usize;
            let mut n_dofs = Vec::with_capacity(iface.normal_cell_ids.len());
            let mut f_dofs = Vec::with_capacity(iface.ferromagnet_cell_ids.len());
            for (&nc, &fc) in iface
                .normal_cell_ids
                .iter()
                .zip(&iface.ferromagnet_cell_ids)
            {
                let nd = layer_cell_to_dof[nl][nc as usize]
                    .ok_or_else(|| EngineError::new("inactive N cell on mixing seam"))?;
                let fd = layer_cell_to_dof[fl][fc as usize]
                    .ok_or_else(|| EngineError::new("inactive F cell on mixing seam"))?;
                n_dofs.push(nd);
                f_dofs.push(fd);
            }
            mixing_seams.push(MixingSeam {
                spec: iface.clone(),
                n_dofs,
                f_dofs,
            });
        }

        let mut tunnel_seams = Vec::with_capacity(desc.tunnel_interfaces.len());
        for iface in &desc.tunnel_interfaces {
            let ml = iface.minus_layer_index as usize;
            let pl = iface.plus_layer_index as usize;
            let mut m_dofs = Vec::with_capacity(iface.minus_cell_ids.len());
            let mut p_dofs = Vec::with_capacity(iface.plus_cell_ids.len());
            for (&mc, &pc) in iface.minus_cell_ids.iter().zip(&iface.plus_cell_ids) {
                let md = layer_cell_to_dof[ml][mc as usize]
                    .ok_or_else(|| EngineError::new("inactive minus cell on tunnel seam"))?;
                let pd = layer_cell_to_dof[pl][pc as usize]
                    .ok_or_else(|| EngineError::new("inactive plus cell on tunnel seam"))?;
                m_dofs.push(md);
                p_dofs.push(pd);
            }
            tunnel_seams.push(TunnelSeam {
                spec: iface.clone(),
                minus_dofs: m_dofs,
                plus_dofs: p_dofs,
            });
        }

        // Merge charge & spin boundary faces keyed by (layer_idx, cell_id, axis, positive_face)
        let mut bf_map = BTreeMap::<(usize, u32, usize, bool), BoundaryFaceEntry>::new();
        for f in &desc.charge_dirichlet_faces {
            let l_idx = f.layer_index as usize;
            let dof = layer_cell_to_dof[l_idx][f.cell_id as usize]
                .ok_or_else(|| EngineError::new("inactive cell on charge Dirichlet face"))?;
            let key = (l_idx, f.cell_id, f.axis as usize, f.positive_face);
            bf_map.insert(
                key,
                BoundaryFaceEntry {
                    dof,
                    axis: f.axis as usize,
                    positive_face: f.positive_face,
                    area_m2: f.face_area_m2,
                    half_thickness_m: f.half_thickness_m,
                    charge_v: Some(f.potential_v),
                    spin_mu: None,
                    trans_derivs: cell_stencils[dof].clone(),
                },
            );
        }
        for f in &desc.spin_dirichlet_faces {
            let l_idx = f.layer_index as usize;
            let dof = layer_cell_to_dof[l_idx][f.cell_id as usize]
                .ok_or_else(|| EngineError::new("inactive cell on spin Dirichlet face"))?;
            let key = (l_idx, f.cell_id, f.axis as usize, f.positive_face);
            bf_map
                .entry(key)
                .and_modify(|e| e.spin_mu = Some(f.spin_potential_v))
                .or_insert_with(|| BoundaryFaceEntry {
                    dof,
                    axis: f.axis as usize,
                    positive_face: f.positive_face,
                    area_m2: f.face_area_m2,
                    half_thickness_m: f.half_thickness_m,
                    charge_v: None,
                    spin_mu: Some(f.spin_potential_v),
                    trans_derivs: cell_stencils[dof].clone(),
                });
        }
        let boundary_faces: Vec<_> = bf_map.into_values().collect();

        // Build vertical z-chains for exact z-column Thomas preconditioner
        let mut z_next: Vec<Option<usize>> = vec![None; n_active];
        let mut z_has_prev: Vec<bool> = vec![false; n_active];
        let mut link_z = |bot: usize, top: usize| {
            if z_next[bot].is_none() && !z_has_prev[top] {
                z_next[bot] = Some(top);
                z_has_prev[top] = true;
            }
        };
        for bf in &bulk_faces {
            if bf.axis == 2 {
                link_z(bf.left_dof, bf.right_dof);
            }
        }
        for ts in &transparent_seams {
            for (&m, &p) in ts.minus_dofs.iter().zip(&ts.plus_dofs) {
                link_z(m, p);
            }
        }
        for ms in &mixing_seams {
            let n_below = ms.spec.normal_n_to_f[2] >= 0.0;
            for (&n, &f) in ms.n_dofs.iter().zip(&ms.f_dofs) {
                if n_below {
                    link_z(n, f);
                } else {
                    link_z(f, n);
                }
            }
        }
        for tbs in &tunnel_seams {
            let zc_m = desc.layers[tbs.spec.minus_layer_index as usize].origin_m[2];
            let zc_p = desc.layers[tbs.spec.plus_layer_index as usize].origin_m[2];
            for (&m, &p) in tbs.minus_dofs.iter().zip(&tbs.plus_dofs) {
                if zc_m <= zc_p {
                    link_z(m, p);
                } else {
                    link_z(p, m);
                }
            }
        }
        let mut vertical_chains = Vec::new();
        for start in 0..n_active {
            if z_has_prev[start] {
                continue;
            }
            let mut chain = vec![start];
            let mut cur = start;
            while let Some(nxt) = z_next[cur] {
                chain.push(nxt);
                cur = nxt;
            }
            vertical_chains.push(chain);
        }

        // Build exact CSR block sparsity graph across active cells
        let mut neighbors: Vec<BTreeSet<usize>> = vec![BTreeSet::new(); n_active];
        for i in 0..n_active {
            neighbors[i].insert(i);
        }
        fn add_stencil_cols(
            neighbors: &mut [BTreeSet<usize>],
            row_a: usize,
            row_b: usize,
            derivs: &[DerivStencil; 3],
            norm_axis: Option<usize>,
        ) {
            for b in 0..3 {
                if norm_axis == Some(b) {
                    continue;
                }
                for term in derivs[b].terms_charge.iter().chain(derivs[b].terms_spin.iter()).flatten() {
                    neighbors[row_a].insert(term.dof);
                    neighbors[row_b].insert(term.dof);
                }
            }
        }
        for bf in &bulk_faces {
            neighbors[bf.left_dof].insert(bf.right_dof);
            neighbors[bf.right_dof].insert(bf.left_dof);
            add_stencil_cols(
                &mut neighbors,
                bf.left_dof,
                bf.right_dof,
                &bf.left_trans_derivs,
                Some(bf.axis),
            );
            add_stencil_cols(
                &mut neighbors,
                bf.left_dof,
                bf.right_dof,
                &bf.right_trans_derivs,
                Some(bf.axis),
            );
        }
        for ts in &transparent_seams {
            for idx in 0..ts.minus_dofs.len() {
                let m = ts.minus_dofs[idx];
                let p = ts.plus_dofs[idx];
                neighbors[m].insert(p);
                neighbors[p].insert(m);
                add_stencil_cols(&mut neighbors, m, p, &ts.minus_trans_derivs[idx], Some(2));
                add_stencil_cols(&mut neighbors, m, p, &ts.plus_trans_derivs[idx], Some(2));
            }
        }
        for ms in &mixing_seams {
            for (&n, &f) in ms.n_dofs.iter().zip(&ms.f_dofs) {
                neighbors[n].insert(f);
                neighbors[f].insert(n);
            }
        }
        for tbs in &tunnel_seams {
            for (&m, &p) in tbs.minus_dofs.iter().zip(&tbs.plus_dofs) {
                neighbors[m].insert(p);
                neighbors[p].insert(m);
            }
        }
        for bf in &boundary_faces {
            add_stencil_cols(&mut neighbors, bf.dof, bf.dof, &bf.trans_derivs, None);
        }

        let mut block_row_ptr = Vec::with_capacity(n_active + 1);
        let mut block_col_idx = Vec::new();
        block_row_ptr.push(0);
        for row in 0..n_active {
            for &col in &neighbors[row] {
                block_col_idx.push(col);
            }
            block_row_ptr.push(block_col_idx.len());
        }

        // Expand block CSR into scalar CSR (row-major 4*row + rc, sorted columns 4*col + cc)
        let n_scalar = 4 * n_active;
        let mut scalar_row_ptr = Vec::with_capacity(n_scalar + 1);
        let mut scalar_col_idx = Vec::with_capacity(16 * block_col_idx.len());
        scalar_row_ptr.push(0);
        for br in 0..n_active {
            let cols = &block_col_idx[block_row_ptr[br]..block_row_ptr[br + 1]];
            for _rc in 0..4 {
                for &bc in cols {
                    for cc in 0..4 {
                        scalar_col_idx.push(4 * bc + cc);
                    }
                }
                scalar_row_ptr.push(scalar_col_idx.len());
            }
        }
        let nnz_scalar = scalar_col_idx.len();
        let n_mag_layers = mag_layer_cell_counts.len();

        Ok(Self {
            desc,
            n_active,
            n_mag_layers,
            mag_layer_cell_counts,
            dof_layer_and_cell,
            active_materials,
            cell_volumes_m3,
            block_row_ptr,
            block_col_idx,
            bulk_faces,
            transparent_seams,
            mixing_seams,
            tunnel_seams,
            boundary_faces,
            vertical_chains,
            v_mid_charge_dirichlet,
            v_max_charge_dirichlet,
            scalar_row_ptr,
            scalar_col_idx,
            csr_vals: vec![0.0; nnz_scalar],
            rhs: vec![0.0; n_scalar],
            solution: vec![0.0; n_scalar],
            last_good_solution: vec![0.0; n_scalar],
            gmres_ws: GmresWorkspace::new(),
            line_scratch: BlockLineScratch::default(),
        })
    }

    pub fn snapshot_state(&self) -> Vec<f64> {
        self.last_good_solution.clone()
    }

    pub fn restore_state(&mut self, snapshot: &[f64]) -> Result<()> {
        if snapshot.len() != self.last_good_solution.len() {
            return Err(EngineError::new(
                "multilayer Tier-2 restore snapshot length mismatch",
            ));
        }
        self.last_good_solution.copy_from_slice(snapshot);
        self.solution.copy_from_slice(snapshot);
        Ok(())
    }

    pub fn commit_current_as_warm_start(&mut self) {
        self.last_good_solution.copy_from_slice(&self.solution);
    }

    fn block_slot(&self, block_row: usize, block_col: usize) -> Option<usize> {
        let start = self.block_row_ptr[block_row];
        let end = self.block_row_ptr[block_row + 1];
        self.block_col_idx[start..end]
            .binary_search(&block_col)
            .ok()
            .map(|offset| start + offset)
    }

    fn add_block4_to_csr(&mut self, block_row: usize, block_col: usize, block: &Block4, scale: f64) {
        let slot = self
            .block_slot(block_row, block_col)
            .expect("precomputed Tier-2 CSR sparsity must contain every assembled block");
        let row_cols_len = self.block_row_ptr[block_row + 1] - self.block_row_ptr[block_row];
        let offset_in_row = slot - self.block_row_ptr[block_row];
        let row_scalar_base = self.scalar_row_ptr[4 * block_row];
        let stride = 4 * row_cols_len;
        for rc in 0..4 {
            let base = row_scalar_base + rc * stride + 4 * offset_in_row;
            for cc in 0..4 {
                self.csr_vals[base + cc] += scale * block[rc][cc];
            }
        }
    }

    fn extract_block4_from_csr(&self, block_row: usize, block_col: usize) -> Block4 {
        let mut out = [[0.0; 4]; 4];
        if let Some(slot) = self.block_slot(block_row, block_col) {
            let row_cols_len = self.block_row_ptr[block_row + 1] - self.block_row_ptr[block_row];
            let offset_in_row = slot - self.block_row_ptr[block_row];
            let row_scalar_base = self.scalar_row_ptr[4 * block_row];
            let stride = 4 * row_cols_len;
            for rc in 0..4 {
                let base = row_scalar_base + rc * stride + 4 * offset_in_row;
                for cc in 0..4 {
                    out[rc][cc] = self.csr_vals[base + cc];
                }
            }
        }
        out
    }

    /// Solve the 3D Valet-Fert + MixingConductance + SML + TunnelBarrier linear system at
    /// `mag_layer_magnetizations` (unit vectors indexed `[mag_layer_idx][cell_id]`) and
    /// `envelope_scale` (multiplier on external Dirichlet potentials).
    pub fn evaluate(
        &mut self,
        mag_layer_magnetizations: &[Vec<[f64; 3]>],
        envelope_scale: f64,
    ) -> Result<MultilayerTier2Solution> {
        if mag_layer_magnetizations.len() != self.n_mag_layers {
            return Err(EngineError::new(
                "multilayer Tier-2 magnetization layer count mismatch",
            ));
        }
        if !envelope_scale.is_finite() {
            return Err(EngineError::new(
                "multilayer Tier-2 non-finite envelope scale",
            ));
        }
        let mut m_active = vec![[0.0_f64; 3]; self.n_active];
        let mut tensors: Vec<Tensor4> = Vec::with_capacity(self.n_active);
        for dof in 0..self.n_active {
            let mat = &self.active_materials[dof];
            let m = if mat.is_magnetic {
                let (l_idx, cid) = self.dof_layer_and_cell[dof];
                let mag_idx = self.desc.layers[l_idx]
                    .magnetic_layer_index
                    .ok_or_else(|| EngineError::new("magnetic cell missing magnetic_layer_index"))?
                    as usize;
                let raw = mag_layer_magnetizations[mag_idx][cid];
                let n = (raw[0] * raw[0] + raw[1] * raw[1] + raw[2] * raw[2]).sqrt();
                if !n.is_finite() || n <= 1.0e-12 {
                    return Err(EngineError::new(
                        "multilayer Tier-2 encountered zero or non-finite magnetization",
                    ));
                }
                [raw[0] / n, raw[1] / n, raw[2] / n]
            } else {
                [0.0; 3]
            };
            m_active[dof] = m;
            tensors.push(build_cell_tensor(mat, m));
        }

        // Zero matrix and RHS
        self.csr_vals.fill(0.0);
        self.rhs.fill(0.0);

        // 1. Bulk interior faces (exact Schur-harmonic normal + flux-matched transverse weights)
        let bulk_count = self.bulk_faces.len();
        for idx in 0..bulk_count {
            let bf = self.bulk_faces[idx].clone();
            self.assemble_conformal_or_harmonic_face(
                bf.left_dof,
                bf.right_dof,
                bf.axis,
                bf.area_m2,
                bf.half_left_m,
                bf.half_right_m,
                &bf.left_trans_derivs,
                &bf.right_trans_derivs,
                &tensors,
                envelope_scale,
            )?;
        }

        // 2. Transparent interfaces across touching layers
        let trans_count = self.transparent_seams.len();
        for s_idx in 0..trans_count {
            let seam_len = self.transparent_seams[s_idx].minus_dofs.len();
            let half_m = self.transparent_seams[s_idx].half_minus_m;
            let half_p = self.transparent_seams[s_idx].half_plus_m;
            for p in 0..seam_len {
                let m_dof = self.transparent_seams[s_idx].minus_dofs[p];
                let p_dof = self.transparent_seams[s_idx].plus_dofs[p];
                let area = self.transparent_seams[s_idx].areas_m2[p];
                let md = self.transparent_seams[s_idx].minus_trans_derivs[p].clone();
                let pd = self.transparent_seams[s_idx].plus_trans_derivs[p].clone();
                self.assemble_conformal_or_harmonic_face(
                    m_dof,
                    p_dof,
                    2,
                    area,
                    half_m,
                    half_p,
                    &md,
                    &pd,
                    &tensors,
                    envelope_scale,
                )?;
            }
        }

        // 3. Bulk reaction blocks
        for dof in 0..self.n_active {
            let mat = &self.active_materials[dof];
            let vol = self.cell_volumes_m3[dof];
            let m = m_active[dof];
            let c_sf = mat.sigma_s_spm * mat.inv_2_lambda_sf_sq;
            let c_j = if mat.is_magnetic {
                mat.sigma_s_spm * mat.inv_2_lambda_j_sq
            } else {
                0.0
            };
            let c_phi = if mat.is_magnetic {
                mat.sigma_s_spm * mat.inv_2_lambda_phi_sq
            } else {
                0.0
            };
            if c_sf == 0.0 && c_j == 0.0 && c_phi == 0.0 {
                continue;
            }
            let mut blk: Block4 = [[0.0; 4]; 4];
            for r in 0..3 {
                for c in 0..3 {
                    blk[1 + r][1 + c] =
                        (if r == c { c_sf + c_phi } else { 0.0 }) - c_phi * m[r] * m[c];
                }
            }
            blk[1][2] += c_j * m[2];
            blk[1][3] -= c_j * m[1];
            blk[2][1] -= c_j * m[2];
            blk[2][3] += c_j * m[0];
            blk[3][1] += c_j * m[1];
            blk[3][2] -= c_j * m[0];
            self.add_block4_to_csr(dof, dof, &blk, vol);
        }

        // 4. MixingConductance + SML seams
        let mix_count = self.mixing_seams.len();
        for mi in 0..mix_count {
            let spec = self.mixing_seams[mi].spec.clone();
            let g_sum = spec.g_up_spm2 + spec.g_down_spm2;
            let g_diff = spec.g_up_spm2 - spec.g_down_spm2;
            let g_r = spec.g_r_spm2;
            let g_i = spec.g_i_spm2;
            let (s_nn, s_nf, s_ff) = if let Some(ref sml) = spec.spin_memory_loss {
                let g_tot = sml.g_n_spm2 + sml.g_f_spm2 + sml.g_lattice_spm2;
                (
                    sml.g_n_spm2 * (sml.g_f_spm2 + sml.g_lattice_spm2) / g_tot,
                    -sml.g_n_spm2 * sml.g_f_spm2 / g_tot,
                    sml.g_f_spm2 * (sml.g_n_spm2 + sml.g_lattice_spm2) / g_tot,
                )
            } else {
                (0.0, 0.0, 0.0)
            };
            let n_pairs = self.mixing_seams[mi].n_dofs.len();
            for p in 0..n_pairs {
                let u = self.mixing_seams[mi].n_dofs[p];
                let v = self.mixing_seams[mi].f_dofs[p];
                let area = spec.face_areas_m2[p];
                let mq = m_active[v];
                let mut b_nn: Block4 = [[0.0; 4]; 4];
                let mut b_nf: Block4 = [[0.0; 4]; 4];
                let mut b_fn: Block4 = [[0.0; 4]; 4];
                let mut b_ff: Block4 = [[0.0; 4]; 4];

                b_nn[0][0] = g_sum;
                b_nf[0][0] = -g_sum;
                b_fn[0][0] = -g_sum;
                b_ff[0][0] = g_sum;
                for a in 0..3 {
                    b_nn[0][1 + a] = 0.5 * g_diff * mq[a];
                    b_nf[0][1 + a] = -0.5 * g_diff * mq[a];
                    b_fn[0][1 + a] = -0.5 * g_diff * mq[a];
                    b_ff[0][1 + a] = 0.5 * g_diff * mq[a];

                    b_nn[1 + a][0] = g_diff * mq[a];
                    b_nf[1 + a][0] = -g_diff * mq[a];
                    b_fn[1 + a][0] = -g_diff * mq[a];
                    b_ff[1 + a][0] = g_diff * mq[a];

                    for b in 0..3 {
                        let d_ab = if a == b { 1.0 } else { 0.0 };
                        let p_par = 0.5 * g_sum * mq[a] * mq[b];
                        let p_perp_sym = g_r * (d_ab - mq[a] * mq[b]);
                        let mut p_perp_skew = 0.0;
                        for c in 0..3 {
                            p_perp_skew += g_i * levi_civita(a, b, c) * mq[c];
                        }
                        let q_abs = p_perp_sym + p_perp_skew;
                        b_nn[1 + a][1 + b] = p_par + q_abs + s_nn * d_ab;
                        b_nf[1 + a][1 + b] = -p_par - q_abs + s_nf * d_ab;
                        b_fn[1 + a][1 + b] = -p_par + s_nf * d_ab;
                        b_ff[1 + a][1 + b] = p_par + s_ff * d_ab;
                    }
                }
                self.add_block4_to_csr(u, u, &b_nn, area);
                self.add_block4_to_csr(u, v, &b_nf, area);
                self.add_block4_to_csr(v, u, &b_fn, area);
                self.add_block4_to_csr(v, v, &b_ff, area);
            }
        }

        // 5. TunnelBarrier (Broken-H1 Robin) seams
        let tun_count = self.tunnel_seams.len();
        for ti in 0..tun_count {
            let spec = self.tunnel_seams[ti].spec.clone();
            let polarized = spec.spin_coupling_mode == ResolvedFemTier2TunnelSpinCouplingIR::Polarized;
            let n_pairs = self.tunnel_seams[ti].minus_dofs.len();
            for p in 0..n_pairs {
                let u = self.tunnel_seams[ti].minus_dofs[p];
                let v = self.tunnel_seams[ti].plus_dofs[p];
                let area = spec.face_areas_m2[p];
                let m_rl = m_active[u];
                let m_fl = m_active[v];
                let cos_th = (m_rl[0] * m_fl[0] + m_rl[1] * m_fl[1] + m_rl[2] * m_fl[2]).clamp(-1.0, 1.0);
                let g_eff = 0.5 * (spec.g_p_spm2 + spec.g_ap_spm2)
                    + 0.5 * (spec.g_p_spm2 - spec.g_ap_spm2) * cos_th;
                let mut b_mm: Block4 = [[0.0; 4]; 4];
                let mut b_mp: Block4 = [[0.0; 4]; 4];
                let mut b_pm: Block4 = [[0.0; 4]; 4];
                let mut b_pp: Block4 = [[0.0; 4]; 4];
                b_mm[0][0] = g_eff;
                b_mp[0][0] = -g_eff;
                b_pm[0][0] = -g_eff;
                b_pp[0][0] = g_eff;
                if polarized {
                    let pt = spec.polarization_t;
                    for a in 0..3 {
                        b_mm[0][1 + a] = 0.5 * pt * g_eff * m_rl[a];
                        b_mp[0][1 + a] = -0.5 * pt * g_eff * m_rl[a];
                        b_pm[0][1 + a] = -0.5 * pt * g_eff * m_rl[a];
                        b_pp[0][1 + a] = 0.5 * pt * g_eff * m_rl[a];

                        b_mm[1 + a][0] = pt * g_eff * m_rl[a];
                        b_mp[1 + a][0] = -pt * g_eff * m_rl[a];
                        b_pm[1 + a][0] = -pt * g_eff * m_rl[a];
                        b_pp[1 + a][0] = pt * g_eff * m_rl[a];

                        b_mm[1 + a][1 + a] = 0.5 * g_eff;
                        b_mp[1 + a][1 + a] = -0.5 * g_eff;
                        b_pm[1 + a][1 + a] = -0.5 * g_eff;
                        b_pp[1 + a][1 + a] = 0.5 * g_eff;
                    }
                }
                self.add_block4_to_csr(u, u, &b_mm, area);
                self.add_block4_to_csr(u, v, &b_mp, area);
                self.add_block4_to_csr(v, u, &b_pm, area);
                self.add_block4_to_csr(v, v, &b_pp, area);
            }
        }

        // 6. External Dirichlet boundary faces (Robin-like exact half-cell FVM fluxes)
        let bf_count = self.boundary_faces.len();
        for bi in 0..bf_count {
            let bf = self.boundary_faces[bi].clone();
            let c_mat = &tensors[bf.dof];
            let cnn = &c_mat[bf.axis][bf.axis];
            let inv_d = 1.0 / bf.half_thickness_m;
            let sign = if bf.positive_face { 1.0 } else { -1.0 };
            let mut active_comp = [false; 4];
            let mut u_b = [0.0_f64; 4];
            if let Some(v) = bf.charge_v {
                active_comp[0] = true;
                u_b[0] = envelope_scale * v;
            }
            if let Some(mu) = bf.spin_mu {
                active_comp[1] = true;
                active_comp[2] = true;
                active_comp[3] = true;
                u_b[1] = envelope_scale * mu[0];
                u_b[2] = envelope_scale * mu[1];
                u_b[3] = envelope_scale * mu[2];
            }

            let mut diag_b = [[0.0; 4]; 4];
            let spin_all_bc = active_comp[1];
            for rc in 0..4 {
                if !active_comp[rc] {
                    continue;
                }
                for cc in 0..4 {
                    if cc == 0 && active_comp[0] {
                        let coeff = bf.area_m2 * cnn[rc][0] * inv_d;
                        diag_b[rc][0] += coeff;
                        self.rhs[4 * bf.dof + rc] += coeff * u_b[0];
                    } else if cc >= 1 && spin_all_bc {
                        let coeff = bf.area_m2 * cnn[rc][cc] * inv_d;
                        diag_b[rc][cc] += coeff;
                        self.rhs[4 * bf.dof + rc] += coeff * u_b[cc];
                    } else if cnn[rc][cc] != 0.0 {
                        // Unconstrained normal component on a half-active face (e.g. Voltage with SpinInsulating)
                        let st = &bf.trans_derivs[bf.axis];
                        for term in (if cc == 0 { &st.terms_charge } else { &st.terms_spin })
                            .iter()
                            .flatten()
                        {
                            let mut blk = [[0.0; 4]; 4];
                            blk[rc][cc] = -sign * bf.area_m2 * cnn[rc][cc] * term.weight;
                            self.add_block4_to_csr(bf.dof, term.dof, &blk, 1.0);
                        }
                        if cc == 0 && st.const_charge != 0.0 {
                            self.rhs[4 * bf.dof + rc] +=
                                sign * bf.area_m2 * cnn[rc][0] * st.const_charge * envelope_scale;
                        }
                    }
                }
                // Tangential contributions to Dirichlet face outward flux
                for b in 0..3 {
                    if b == bf.axis {
                        continue;
                    }
                    let c_ab = &c_mat[bf.axis][b];
                    let st = &bf.trans_derivs[b];
                    for cc in 0..4 {
                        if c_ab[rc][cc] == 0.0 {
                            continue;
                        }
                        for term in (if cc == 0 { &st.terms_charge } else { &st.terms_spin })
                            .iter()
                            .flatten()
                        {
                            let mut blk = [[0.0; 4]; 4];
                            blk[rc][cc] = -sign * bf.area_m2 * c_ab[rc][cc] * term.weight;
                            self.add_block4_to_csr(bf.dof, term.dof, &blk, 1.0);
                        }
                        if cc == 0 && st.const_charge != 0.0 {
                            self.rhs[4 * bf.dof + rc] +=
                                sign * bf.area_m2 * c_ab[rc][0] * st.const_charge * envelope_scale;
                        }
                    }
                }
            }
            self.add_block4_to_csr(bf.dof, bf.dof, &diag_b, 1.0);
        }

        // 7. Build exact vertical-column 4x4 block-tridiagonal Thomas preconditioner
        let mut systems = Vec::with_capacity(self.vertical_chains.len());
        for chain in &self.vertical_chains {
            let len = chain.len();
            let mut diagonal = Vec::with_capacity(len);
            let mut lower = Vec::with_capacity(len.saturating_sub(1));
            let mut upper = Vec::with_capacity(len.saturating_sub(1));
            for k in 0..len {
                diagonal.push(self.extract_block4_from_csr(chain[k], chain[k]));
                if k + 1 < len {
                    upper.push(self.extract_block4_from_csr(chain[k], chain[k + 1]));
                    lower.push(self.extract_block4_from_csr(chain[k + 1], chain[k]));
                }
            }
            systems.push(BlockLineSystem {
                indices: chain.clone(),
                diagonal,
                lower,
                upper,
            });
        }
        let preconditioner = BlockLinePreconditioner::new(systems)?;

        // 8. Left-preconditioned restarted GMRES(60) with true unpreconditioned residual gate
        let n_scalar = 4 * self.n_active;
        let rhs_norm = norm(&self.rhs).max(SMALL_DENOM);
        let mut prec_rhs = vec![0.0; n_scalar];
        preconditioner.apply_into(&self.rhs, &mut prec_rhs, &mut self.line_scratch);
        let prec_rhs_norm = norm(&prec_rhs).max(SMALL_DENOM);

        // Warm-start from last accepted step unless zero/fresh
        self.solution.copy_from_slice(&self.last_good_solution);

        let mut total_iters = 0usize;
        let mut tmp_ax = vec![0.0; n_scalar];
        let mut tmp_diff = vec![0.0; n_scalar];
        let max_iters = self.desc.linear_max_iters as usize;
        let mut rel_res;

        // First check if warm start or preconditioner exactness already meets true residual target
        self.spmv(&self.solution, &mut tmp_ax);
        for i in 0..n_scalar {
            tmp_diff[i] = self.rhs[i] - tmp_ax[i];
        }
        rel_res = norm(&tmp_diff) / rhs_norm;

        let mut prec_tol = 0.25 * self.desc.linear_rel_tol * prec_rhs_norm;
        let mut passes = 0;
        while rel_res > self.desc.linear_rel_tol && passes < 4 {
            if total_iters >= max_iters {
                break;
            }
            let remaining = max_iters - total_iters;
            let row_ptr = &self.scalar_row_ptr;
            let col_idx = &self.scalar_col_idx;
            let csr_vals = &self.csr_vals;
            let precond = &preconditioner;
            let line_scratch = &mut self.line_scratch;
            let iters = restarted_gmres_into(
                &prec_rhs,
                60,
                remaining,
                prec_tol,
                &mut self.solution,
                &mut self.gmres_ws,
                |x, y| {
                    spmv_csr(row_ptr, col_idx, csr_vals, x, &mut tmp_ax);
                    precond.apply_into(&tmp_ax, y, line_scratch);
                    Ok(())
                },
            )?;
            total_iters += iters;
            self.spmv(&self.solution, &mut tmp_ax);
            for i in 0..n_scalar {
                tmp_diff[i] = self.rhs[i] - tmp_ax[i];
            }
            rel_res = norm(&tmp_diff) / rhs_norm;
            if rel_res > self.desc.linear_rel_tol {
                prec_tol *= 0.05;
            }
            passes += 1;
        }
        if !rel_res.is_finite() || rel_res > self.desc.linear_rel_tol {
            return Err(EngineError::new(format!(
                "multilayer Tier-2 CPU GMRES failed to reach rel_tol={:.3e}: rel_res={:.3e} after {total_iters} iters",
                self.desc.linear_rel_tol, rel_res
            )));
        }
        if self.solution.iter().any(|v| !v.is_finite()) {
            return Err(EngineError::new(
                "multilayer Tier-2 CPU solution contains non-finite entries",
            ));
        }
        self.last_good_solution.copy_from_slice(&self.solution);

        // 9. Post-solve unpack, interface observables, Onsager/SML checks, and Gilbert torque T_G
        let mut potential_v_per_layer: Vec<Vec<f64>> = self
            .desc
            .layers
            .iter()
            .map(|l| vec![0.0; l.grid_cells[0] * l.grid_cells[1] * l.grid_cells[2]])
            .collect();
        let mut mu_s_v_per_layer: Vec<Vec<[f64; 3]>> = self
            .desc
            .layers
            .iter()
            .map(|l| vec![[0.0; 3]; l.grid_cells[0] * l.grid_cells[1] * l.grid_cells[2]])
            .collect();
        for dof in 0..self.n_active {
            let (l_idx, cid) = self.dof_layer_and_cell[dof];
            potential_v_per_layer[l_idx][cid] = self.solution[4 * dof];
            mu_s_v_per_layer[l_idx][cid] = [
                self.solution[4 * dof + 1],
                self.solution[4 * dof + 2],
                self.solution[4 * dof + 3],
            ];
        }

        // Terminal current evaluated directly on high-voltage Dirichlet faces (outward from electrode into device)
        let mut total_charge_current_a = 0.0;
        for bf in &self.boundary_faces {
            let Some(v_raw) = bf.charge_v else {
                continue;
            };
            let v_bc = envelope_scale * v_raw;
            if v_raw > self.v_mid_charge_dirichlet
                || (self.v_max_charge_dirichlet - self.v_mid_charge_dirichlet).abs() <= 1.0e-30
            {
                let c_mat = &tensors[bf.dof];
                let cnn = &c_mat[bf.axis][bf.axis];
                let sign = if bf.positive_face { 1.0 } else { -1.0 };
                let u_i = [
                    self.solution[4 * bf.dof],
                    self.solution[4 * bf.dof + 1],
                    self.solution[4 * bf.dof + 2],
                    self.solution[4 * bf.dof + 3],
                ];
                let mut u_b = [0.0; 4];
                u_b[0] = v_bc;
                let spin_bc = bf.spin_mu.map(|mu| [envelope_scale * mu[0], envelope_scale * mu[1], envelope_scale * mu[2]]);
                if let Some(mu) = spin_bc {
                    u_b[1] = mu[0];
                    u_b[2] = mu[1];
                    u_b[3] = mu[2];
                }
                let mut flux_out_device = 0.0;
                for cc in 0..4 {
                    if cc == 0 || spin_bc.is_some() {
                        flux_out_device +=
                            bf.area_m2 * cnn[0][cc] * (u_i[cc] - u_b[cc]) / bf.half_thickness_m;
                    } else if cnn[0][cc] != 0.0 {
                        let d_n = eval_stencil(&bf.trans_derivs[bf.axis], false, &self.solution, cc, envelope_scale);
                        flux_out_device -= sign * bf.area_m2 * cnn[0][cc] * d_n;
                    }
                }
                for b in 0..3 {
                    if b == bf.axis {
                        continue;
                    }
                    let c_ab = &c_mat[bf.axis][b];
                    for cc in 0..4 {
                        if c_ab[0][cc] != 0.0 {
                            let d_b = eval_stencil(&bf.trans_derivs[b], cc == 0, &self.solution, cc, envelope_scale);
                            flux_out_device -= sign * bf.area_m2 * c_ab[0][cc] * d_b;
                        }
                    }
                }
                // Current entering from high-V electrode into device is -flux_out_device
                total_charge_current_a += -flux_out_device;
            }
        }

        // Torque T_G on magnetic cells + interface observables
        let mut magnetic_layer_torque_g_per_s: Vec<Vec<[f64; 3]>> = self
            .mag_layer_cell_counts
            .iter()
            .map(|&n| vec![[0.0; 3]; n])
            .collect();
        let prefactor = -(self.desc.gamma_e_rad_per_s_t * HBAR_J_S) / (2.0 * ELEMENTARY_CHARGE_C);
        let mut integral_wt = [0.0_f64; 3];
        let mut integral_expected_wt = [0.0_f64; 3];
        let mut max_torque_sq = 0.0_f64;

        for dof in 0..self.n_active {
            let mat = &self.active_materials[dof];
            if mat.is_torque_target && mat.is_magnetic {
                let c_j = mat.sigma_s_spm * mat.inv_2_lambda_j_sq;
                let c_phi = mat.sigma_s_spm * mat.inv_2_lambda_phi_sq;
                if c_j != 0.0 || c_phi != 0.0 {
                    let m = m_active[dof];
                    let mu = [
                        self.solution[4 * dof + 1],
                        self.solution[4 * dof + 2],
                        self.solution[4 * dof + 3],
                    ];
                    let mu_x_m = cross3(mu, m);
                    let m_x_muxm = cross3(m, mu_x_m);
                    let sink = [
                        c_j * mu_x_m[0] + c_phi * m_x_muxm[0],
                        c_j * mu_x_m[1] + c_phi * m_x_muxm[1],
                        c_j * mu_x_m[2] + c_phi * m_x_muxm[2],
                    ];
                    let (l_idx, cid) = self.dof_layer_and_cell[dof];
                    let mag_idx = self.desc.layers[l_idx].magnetic_layer_index.unwrap() as usize;
                    let factor = prefactor / mat.ms_apm;
                    let vol = self.cell_volumes_m3[dof];
                    for c in 0..3 {
                        let t_c = factor * sink[c];
                        magnetic_layer_torque_g_per_s[mag_idx][cid][c] += t_c;
                        integral_expected_wt[c] += prefactor * vol * sink[c];
                    }
                }
            }
        }

        let mut interface_observations = Vec::with_capacity(self.mixing_seams.len());
        let mut max_onsager_asymmetry = 0.0_f64;
        let mut max_sml_flux_balance_err_a = 0.0_f64;
        let mut total_sml_power_w = 0.0_f64;

        for ms in &self.mixing_seams {
            let spec = &ms.spec;
            let g_up = spec.g_up_spm2;
            let g_down = spec.g_down_spm2;
            let g_sum = g_up + g_down;
            let g_diff = g_up - g_down;
            let g_r = spec.g_r_spm2;
            let g_i = spec.g_i_spm2;
            let has_sml = spec.spin_memory_loss.is_some();
            let (g_n, g_f, g_r_lat) = spec
                .spin_memory_loss
                .as_ref()
                .map_or((0.0, 0.0, 1.0), |s| (s.g_n_spm2, s.g_f_spm2, s.g_lattice_spm2));
            let g_tot = g_n + g_f + g_r_lat;
            let s_nn = if has_sml { g_n * (g_f + g_r_lat) / g_tot } else { 0.0 };
            let s_nf = if has_sml { -g_n * g_f / g_tot } else { 0.0 };
            let s_ff = if has_sml { g_f * (g_n + g_r_lat) / g_tot } else { 0.0 };

            let mut obs = MultilayerTier2InterfaceObs {
                id: spec.id.clone(),
                charge_current_a: 0.0,
                incoming_longitudinal_a: [0.0; 3],
                backflow_longitudinal_a: [0.0; 3],
                absorbed_transverse_a: [0.0; 3],
                normal_to_reservoir_a: [0.0; 3],
                ferromagnet_to_reservoir_a: [0.0; 3],
                reservoir_to_lattice_a: [0.0; 3],
                from_side_outgoing_a: [0.0; 3],
                to_side_transmitted_a: [0.0; 3],
                sml_surface_power_w: 0.0,
                onsager_matrix_asymmetry: 0.0,
                flux_balance_abs_error_a: 0.0,
            };

            for p in 0..ms.n_dofs.len() {
                let u = ms.n_dofs[p];
                let v = ms.f_dofs[p];
                let area = spec.face_areas_m2[p];
                let mq = m_active[v];

                // Onsager D * B symmetry check (longitudinal + SML)
                let mut b8 = [[0.0_f64; 8]; 8];
                b8[0][0] = g_sum;
                b8[0][4] = -g_sum;
                b8[4][0] = -g_sum;
                b8[4][4] = g_sum;
                for a in 0..3 {
                    b8[0][1 + a] = 0.5 * g_diff * mq[a];
                    b8[0][5 + a] = -0.5 * g_diff * mq[a];
                    b8[4][1 + a] = -0.5 * g_diff * mq[a];
                    b8[4][5 + a] = 0.5 * g_diff * mq[a];

                    b8[1 + a][0] = 0.5 * g_diff * mq[a];
                    b8[5 + a][0] = -0.5 * g_diff * mq[a];
                    b8[1 + a][4] = -0.5 * g_diff * mq[a];
                    b8[5 + a][4] = 0.5 * g_diff * mq[a];
                    for b in 0..3 {
                        let p_ab = 0.25 * g_sum * mq[a] * mq[b];
                        let d_ab = if a == b { 1.0 } else { 0.0 };
                        b8[1 + a][1 + b] = p_ab + 0.5 * s_nn * d_ab;
                        b8[1 + a][5 + b] = -p_ab + 0.5 * s_nf * d_ab;
                        b8[5 + a][1 + b] = -p_ab + 0.5 * s_nf * d_ab;
                        b8[5 + a][5 + b] = p_ab + 0.5 * s_ff * d_ab;
                    }
                }
                let mut max_entry = 1.0e-30_f64;
                let mut max_asym = 0.0_f64;
                for r in 0..8 {
                    for c in 0..8 {
                        max_entry = max_entry.max(b8[r][c].abs());
                        max_asym = max_asym.max((b8[r][c] - b8[c][r]).abs());
                    }
                }
                obs.onsager_matrix_asymmetry = obs.onsager_matrix_asymmetry.max(max_asym / max_entry);

                let v_n = self.solution[4 * u];
                let v_f = self.solution[4 * v];
                let mu_n = [
                    self.solution[4 * u + 1],
                    self.solution[4 * u + 2],
                    self.solution[4 * u + 3],
                ];
                let mu_f = [
                    self.solution[4 * v + 1],
                    self.solution[4 * v + 2],
                    self.solution[4 * v + 3],
                ];
                let dv = v_n - v_f;
                let dmu = [mu_n[0] - mu_f[0], mu_n[1] - mu_f[1], mu_n[2] - mu_f[2]];
                let m_dot_dmu = mq[0] * dmu[0] + mq[1] * dmu[1] + mq[2] * dmu[2];

                obs.charge_current_a += area * (g_sum * dv + 0.5 * g_diff * m_dot_dmu);
                let inc = [g_diff * dv * mq[0], g_diff * dv * mq[1], g_diff * dv * mq[2]];
                let back = [
                    0.5 * g_sum * m_dot_dmu * mq[0],
                    0.5 * g_sum * m_dot_dmu * mq[1],
                    0.5 * g_sum * m_dot_dmu * mq[2],
                ];
                let dmu_x_m = cross3(dmu, mq);
                let m_x_dmuxm = cross3(mq, dmu_x_m);
                let abs_perp = [
                    g_r * m_x_dmuxm[0] + g_i * dmu_x_m[0],
                    g_r * m_x_dmuxm[1] + g_i * dmu_x_m[1],
                    g_r * m_x_dmuxm[2] + g_i * dmu_x_m[2],
                ];
                let (q_nr, q_fr, q_rl, p_surf) = if has_sml {
                    let mu_res = [
                        (g_n * mu_n[0] + g_f * mu_f[0]) / g_tot,
                        (g_n * mu_n[1] + g_f * mu_f[1]) / g_tot,
                        (g_n * mu_n[2] + g_f * mu_f[2]) / g_tot,
                    ];
                    let qn = [
                        g_n * (mu_n[0] - mu_res[0]),
                        g_n * (mu_n[1] - mu_res[1]),
                        g_n * (mu_n[2] - mu_res[2]),
                    ];
                    let qf = [
                        g_f * (mu_f[0] - mu_res[0]),
                        g_f * (mu_f[1] - mu_res[1]),
                        g_f * (mu_f[2] - mu_res[2]),
                    ];
                    let qr = [
                        g_r_lat * mu_res[0],
                        g_r_lat * mu_res[1],
                        g_r_lat * mu_res[2],
                    ];
                    let p_s = 0.5
                        * (g_n * ((mu_n[0] - mu_res[0]).powi(2)
                            + (mu_n[1] - mu_res[1]).powi(2)
                            + (mu_n[2] - mu_res[2]).powi(2))
                            + g_f * ((mu_f[0] - mu_res[0]).powi(2)
                                + (mu_f[1] - mu_res[1]).powi(2)
                                + (mu_f[2] - mu_res[2]).powi(2))
                            + g_r_lat
                                * (mu_res[0].powi(2) + mu_res[1].powi(2) + mu_res[2].powi(2)));
                    (qn, qf, qr, p_s)
                } else {
                    ([0.0; 3], [0.0; 3], [0.0; 3], 0.0)
                };
                for c in 0..3 {
                    let q_out = inc[c] + back[c] + abs_perp[c] + q_nr[c];
                    let q_to = inc[c] + back[c] - q_fr[c];
                    obs.incoming_longitudinal_a[c] += area * inc[c];
                    obs.backflow_longitudinal_a[c] += area * back[c];
                    obs.absorbed_transverse_a[c] += area * abs_perp[c];
                    obs.normal_to_reservoir_a[c] += area * q_nr[c];
                    obs.ferromagnet_to_reservoir_a[c] += area * q_fr[c];
                    obs.reservoir_to_lattice_a[c] += area * q_rl[c];
                    obs.from_side_outgoing_a[c] += area * q_out;
                    obs.to_side_transmitted_a[c] += area * q_to;
                }
                obs.sml_surface_power_w += area * p_surf;

                if spec.is_torque_target_f && self.active_materials[v].is_torque_target {
                    let mat_f = &self.active_materials[v];
                    let vol_f = self.cell_volumes_m3[v];
                    let (fl_idx, f_cid) = self.dof_layer_and_cell[v];
                    let mag_idx = self.desc.layers[fl_idx].magnetic_layer_index.unwrap() as usize;
                    let factor = (prefactor / mat_f.ms_apm) * (area / vol_f);
                    for c in 0..3 {
                        magnetic_layer_torque_g_per_s[mag_idx][f_cid][c] += factor * abs_perp[c];
                        integral_expected_wt[c] += prefactor * area * abs_perp[c];
                    }
                }
            }
            for c in 0..3 {
                let err = (obs.from_side_outgoing_a[c]
                    - (obs.to_side_transmitted_a[c]
                        + obs.absorbed_transverse_a[c]
                        + obs.reservoir_to_lattice_a[c]))
                    .abs();
                obs.flux_balance_abs_error_a = obs.flux_balance_abs_error_a.max(err);
            }
            max_onsager_asymmetry = max_onsager_asymmetry.max(obs.onsager_matrix_asymmetry);
            max_sml_flux_balance_err_a = max_sml_flux_balance_err_a.max(obs.flux_balance_abs_error_a);
            total_sml_power_w += obs.sml_surface_power_w;
            interface_observations.push(obs);
        }

        // Accumulate total actual Ms*V*T_G for torque balance verification
        let mut abs_wt_scale = 0.0_f64;
        for dof in 0..self.n_active {
            let mat = &self.active_materials[dof];
            if !mat.is_magnetic || !mat.is_torque_target {
                continue;
            }
            let (l_idx, cid) = self.dof_layer_and_cell[dof];
            let mag_idx = self.desc.layers[l_idx].magnetic_layer_index.unwrap() as usize;
            let tg = magnetic_layer_torque_g_per_s[mag_idx][cid];
            let tg_sq = tg[0] * tg[0] + tg[1] * tg[1] + tg[2] * tg[2];
            max_torque_sq = max_torque_sq.max(tg_sq);
            let w_vol = mat.ms_apm * self.cell_volumes_m3[dof];
            abs_wt_scale += w_vol * tg_sq.sqrt();
            for c in 0..3 {
                integral_wt[c] += w_vol * tg[c];
            }
        }
        let exp_wt_norm = (integral_expected_wt[0].powi(2)
            + integral_expected_wt[1].powi(2)
            + integral_expected_wt[2].powi(2))
        .sqrt();
        let diff_wt = [
            integral_wt[0] - integral_expected_wt[0],
            integral_wt[1] - integral_expected_wt[1],
            integral_wt[2] - integral_expected_wt[2],
        ];
        let torque_balance_rel_error = (diff_wt[0].powi(2) + diff_wt[1].powi(2) + diff_wt[2].powi(2))
            .sqrt()
            / exp_wt_norm.max(abs_wt_scale).max(SMALL_DENOM);

        Ok(MultilayerTier2Solution {
            potential_v_per_layer,
            mu_s_v_per_layer,
            magnetic_layer_torque_g_per_s,
            interface_observations,
            telemetry: MultilayerTier2Telemetry {
                linear_iterations: total_iters,
                relative_residual: rel_res,
                max_onsager_asymmetry,
                max_sml_flux_balance_err_a,
                total_sml_power_w,
                total_charge_current_a,
                max_torque_per_s: max_torque_sq.sqrt(),
                torque_balance_rel_error,
            },
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn assemble_conformal_or_harmonic_face(
        &mut self,
        left_dof: usize,
        right_dof: usize,
        axis: usize,
        area_m2: f64,
        half_left_m: f64,
        half_right_m: f64,
        left_trans_derivs: &[DerivStencil; 3],
        right_trans_derivs: &[DerivStencil; 3],
        tensors: &[Tensor4],
        envelope_scale: f64,
    ) -> Result<()> {
        let c_l = &tensors[left_dof];
        let c_r = &tensors[right_dof];
        let cnn_l = c_l[axis][axis];
        let cnn_r = c_r[axis][axis];
        let inv_l = inverse4(cnn_l).ok_or_else(|| {
            EngineError::new("multilayer Tier-2 singular left cell normal constitutive block")
        })?;
        let inv_r = inverse4(cnn_r).ok_or_else(|| {
            EngineError::new("multilayer Tier-2 singular right cell normal constitutive block")
        })?;
        // Sum (d_L * C_R + d_R * C_L) and form K_{f,nn} = C_L * (d_L C_R + d_R C_L)^{-1} * C_R
        let mut denom = [[0.0; 4]; 4];
        for r in 0..4 {
            for c in 0..4 {
                denom[r][c] = half_left_m * cnn_r[r][c] + half_right_m * cnn_l[r][c];
            }
        }
        let inv_denom = inverse4(denom).ok_or_else(|| {
            EngineError::new("multilayer Tier-2 singular Schur harmonic interface denominator")
        })?;
        let k_nn = multiply4(cnn_l, multiply4(inv_denom, cnn_r));
        let mut w_l = multiply4(k_nn, inv_l);
        let mut w_r = multiply4(k_nn, inv_r);
        for r in 0..4 {
            for c in 0..4 {
                w_l[r][c] *= half_left_m;
                w_r[r][c] *= half_right_m;
            }
        }

        self.add_block4_to_csr(left_dof, left_dof, &k_nn, area_m2);
        self.add_block4_to_csr(right_dof, right_dof, &k_nn, area_m2);
        self.add_block4_to_csr(left_dof, right_dof, &k_nn, -area_m2);
        self.add_block4_to_csr(right_dof, left_dof, &k_nn, -area_m2);

        // Transverse flux terms: -area * W_L * C_{L,axis,b} * d_b u|_L - area * W_R * C_{R,axis,b} * d_b u|_R
        for b in 0..3 {
            if b == axis {
                continue;
            }
            let wc_l = multiply4(w_l, c_l[axis][b]);
            let wc_r = multiply4(w_r, c_r[axis][b]);
            for side in 0..2 {
                let (wc, deriv) = if side == 0 {
                    (&wc_l, &left_trans_derivs[b])
                } else {
                    (&wc_r, &right_trans_derivs[b])
                };
                for cc in 0..4 {
                    let terms = if cc == 0 {
                        &deriv.terms_charge
                    } else {
                        &deriv.terms_spin
                    };
                    for term in terms.iter().flatten() {
                        let mut col_blk_l = [[0.0; 4]; 4];
                        let mut has_nz = false;
                        for rc in 0..4 {
                            let val = wc[rc][cc] * term.weight * area_m2;
                            if val != 0.0 {
                                col_blk_l[rc][cc] = -val;
                                has_nz = true;
                            }
                        }
                        if has_nz {
                            self.add_block4_to_csr(left_dof, term.dof, &col_blk_l, 1.0);
                            self.add_block4_to_csr(right_dof, term.dof, &col_blk_l, -1.0);
                        }
                    }
                    if cc == 0 && deriv.const_charge != 0.0 {
                        let c_val = deriv.const_charge * envelope_scale * area_m2;
                        for rc in 0..4 {
                            let d_rhs = wc[rc][0] * c_val;
                            self.rhs[4 * left_dof + rc] += d_rhs;
                            self.rhs[4 * right_dof + rc] -= d_rhs;
                        }
                    }
                }
            }
        }
        Ok(())
    }

    fn spmv(&self, x: &[f64], y: &mut [f64]) {
        spmv_csr(&self.scalar_row_ptr, &self.scalar_col_idx, &self.csr_vals, x, y);
    }
}

fn spmv_csr(row_ptr: &[usize], col_idx: &[usize], vals: &[f64], x: &[f64], y: &mut [f64]) {
    let n = row_ptr.len() - 1;
    for r in 0..n {
        let mut acc = 0.0;
        for idx in row_ptr[r]..row_ptr[r + 1] {
            acc += vals[idx] * x[col_idx[idx]];
        }
        y[r] = acc;
    }
}

fn eval_stencil(
    st: &DerivStencil,
    is_charge: bool,
    sol: &[f64],
    comp: usize,
    envelope_scale: f64,
) -> f64 {
    let mut acc = if is_charge {
        st.const_charge * envelope_scale
    } else {
        0.0
    };
    let terms = if is_charge {
        &st.terms_charge
    } else {
        &st.terms_spin
    };
    for term in terms.iter().flatten() {
        acc += term.weight * sol[4 * term.dof + comp];
    }
    acc
}

fn build_cell_tensor(mat: &ResolvedFdmMultilayerTier2CellMaterialIR, m: [f64; 3]) -> Tensor4 {
    let mut c: Tensor4 = [[[[0.0; 4]; 4]; 3]; 3];
    let sigma = mat.sigma_spm;
    let sigma_par = mat.sigma_parallel_spm;
    let sigma_perp = mat.sigma_perpendicular_spm;
    let sigma_ahe = if mat.is_magnetic { mat.sigma_ahe_spm } else { 0.0 };
    let sigma_s = mat.sigma_s_spm;
    let p_pol = if mat.is_magnetic { mat.polarization_p } else { 0.0 };
    let theta_sh = mat.theta_sh;

    for a in 0..3 {
        for b in 0..3 {
            let d_ab = if a == b { 1.0 } else { 0.0 };
            let mut c00 = sigma_perp * d_ab + (sigma_par - sigma_perp) * m[a] * m[b];
            for k in 0..3 {
                c00 += sigma_ahe * levi_civita(a, k, b) * m[k];
            }
            c[a][b][0][0] = c00;
            for s in 0..3 {
                let e_abs = levi_civita(a, b, s);
                let pm_d = p_pol * sigma * m[s] * d_ab;
                c[a][b][0][1 + s] = 0.5 * (pm_d + theta_sh * sigma * e_abs);
                c[a][b][1 + s][0] = pm_d + theta_sh * sigma * e_abs;
                c[a][b][1 + s][1 + s] = 0.5 * sigma_s * d_ab;
            }
        }
    }
    c
}

#[inline]
fn levi_civita(i: usize, j: usize, k: usize) -> f64 {
    if i == j || j == k || i == k {
        0.0
    } else if (j + 3 - i) % 3 == 1 {
        1.0
    } else {
        -1.0
    }
}

#[inline]
fn cross3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fdm::cpu::transport::{
        ChargeBoundaryCondition, ChargeBoundaryConditions, CoupledChargeSpinBoundaryConditions,
        CoupledChargeSpinMaterialFields, CoupledChargeSpinProblem, CoupledChargeSpinSolverConfig,
        OrientedSpinInterface, ReciprocalConstitutiveMaterial, SpinBoundaryCondition,
        SpinBoundaryConditions, SpinInterfaceLaw, SpinMemoryLossReservoirLaw, SpinReactionLengths,
        SpinTorqueTargets, StructuredSpinFace,
    };
    use crate::fdm::shared::types::{CellSize, GridShape};
    use fullmag_ir::{
        ChargePotentialGaugeIR, ChargeSolverPolicyIR, ChargeTransportDefinitionIR,
        LinearTransportSolverPolicyIR, ResolvedFdmMultilayerTier2ChargeDirichletFaceIR,
        ResolvedFdmMultilayerTier2LayerIR, ResolvedFdmMultilayerTier2SpinDirichletFaceIR,
        SpinMemoryLossReservoirIR,
    };

    fn dummy_charge_def() -> ChargeTransportDefinitionIR {
        ChargeTransportDefinitionIR {
            domain: Vec::new(),
            materials: Vec::new(),
            boundaries: Vec::new(),
            gauge: ChargePotentialGaugeIR::DirichletReference,
            solver: ChargeSolverPolicyIR {
                engine: "auto".to_string(),
                linear: LinearTransportSolverPolicyIR {
                    relative_tolerance: 1.0e-12,
                    absolute_tolerance: 0.0,
                    max_iterations: 2000,
                },
                physical_residual_version: "transport_balance_integrated_l2.v1".to_string(),
                operator_version: "fdm_charge_spin_multilayer_fv.v1".to_string(),
            },
            conservative_current_view: None,
            conservative_current_source: None,
            external_lead_preparation: None,
            structured_current_closure: None,
        }
    }

    #[test]
    fn uniform_dz_bilayer_matches_single_grid_coupled_charge_spin_to_1e_10() {
        let dx = 4.0e-9;
        let dy = 4.0e-9;
        let dz = 1.0e-9;
        let gamma0 = 2.211e5;
        let gamma_e = gamma0 / (4.0 * std::f64::consts::PI * 1.0e-7);

        // 1. 3D (2x2x4) single-layer FM with AMR, AHE, SHE/ISHE, P, and bulk reactions
        {
            let (nx, ny, nz) = (2usize, 2usize, 4usize);
            let count = nx * ny * nz;
            let grid = GridShape::new(nx, ny, nz).unwrap();
            let mat_fm = ReciprocalConstitutiveMaterial {
                sigma_s_per_m: 2.0e6,
                sigma_spin_s_per_m: 1.8e6,
                sigma_parallel_s_per_m: 2.2e6,
                sigma_perpendicular_s_per_m: 1.9e6,
                sigma_ahe_s_per_m: 0.05e6,
                polarization: 0.4,
                spin_hall_angle: 0.08,
            };
            let react_fm = SpinReactionLengths {
                spin_flip_m: Some(10.0e-9),
                exchange_m: Some(1.5e-9),
                dephasing_m: Some(2.0e-9),
            };
            let m_fm = [0.6, 0.0, 0.8];
            let ms_fm = 1.0e6;
            let ref_prob = CoupledChargeSpinProblem::new(
                grid,
                CellSize { dx, dy, dz },
                CoupledChargeSpinMaterialFields {
                    magnetic_active_mask: vec![true; count],
                    reciprocal: vec![mat_fm; count],
                    magnetization: vec![m_fm; count],
                    reactions: vec![react_fm; count],
                },
                None,
                CoupledChargeSpinBoundaryConditions {
                    charge: ChargeBoundaryConditions {
                        z_min: ChargeBoundaryCondition::Voltage(0.05),
                        z_max: ChargeBoundaryCondition::Voltage(0.0),
                        ..Default::default()
                    },
                    spin: SpinBoundaryConditions {
                        z_min: SpinBoundaryCondition::SpinSink,
                        z_max: SpinBoundaryCondition::SpinSink,
                        ..Default::default()
                    },
                },
            )
            .unwrap()
            .with_torque_targets(SpinTorqueTargets {
                target_cells: vec![true; count],
                saturation_magnetization_a_per_m: vec![ms_fm; count],
                gamma_e_rad_per_s_t: gamma_e,
            })
            .unwrap();
            let ref_sol = ref_prob
                .solve(
                    CoupledChargeSpinSolverConfig {
                        relative_tolerance: 1.0e-13,
                        absolute_tolerance: 1.0e-18,
                        relative_update_tolerance: 1.0e-12,
                        ..Default::default()
                    },
                    None,
                )
                .expect("3D single-layer FM M2 solve must succeed");

            let fm_mat = ResolvedFdmMultilayerTier2CellMaterialIR {
                sigma_spm: mat_fm.sigma_s_per_m,
                sigma_parallel_spm: mat_fm.sigma_parallel_s_per_m,
                sigma_perpendicular_spm: mat_fm.sigma_perpendicular_s_per_m,
                sigma_ahe_spm: mat_fm.sigma_ahe_s_per_m,
                sigma_s_spm: mat_fm.sigma_spin_s_per_m,
                polarization_p: mat_fm.polarization,
                theta_sh: mat_fm.spin_hall_angle,
                inv_2_lambda_sf_sq: 0.5 / (10.0e-9_f64.powi(2)),
                inv_2_lambda_j_sq: 0.5 / (1.5e-9_f64.powi(2)),
                inv_2_lambda_phi_sq: 0.5 / (2.0e-9_f64.powi(2)),
                ms_apm: ms_fm,
                is_magnetic: true,
                is_torque_target: true,
            };
            let mut c_bcs = Vec::new();
            let mut s_bcs = Vec::new();
            for y in 0..ny {
                for x in 0..nx {
                    let bot_id = (x + nx * y) as u32;
                    let top_id = (x + nx * (y + ny * (nz - 1))) as u32;
                    c_bcs.push(ResolvedFdmMultilayerTier2ChargeDirichletFaceIR {
                        layer_index: 0,
                        cell_id: bot_id,
                        axis: 2,
                        positive_face: false,
                        face_area_m2: dx * dy,
                        half_thickness_m: 0.5 * dz,
                        potential_v: 0.05,
                    });
                    c_bcs.push(ResolvedFdmMultilayerTier2ChargeDirichletFaceIR {
                        layer_index: 0,
                        cell_id: top_id,
                        axis: 2,
                        positive_face: true,
                        face_area_m2: dx * dy,
                        half_thickness_m: 0.5 * dz,
                        potential_v: 0.0,
                    });
                    s_bcs.push(ResolvedFdmMultilayerTier2SpinDirichletFaceIR {
                        layer_index: 0,
                        cell_id: bot_id,
                        axis: 2,
                        positive_face: false,
                        face_area_m2: dx * dy,
                        half_thickness_m: 0.5 * dz,
                        spin_potential_v: [0.0; 3],
                    });
                    s_bcs.push(ResolvedFdmMultilayerTier2SpinDirichletFaceIR {
                        layer_index: 0,
                        cell_id: top_id,
                        axis: 2,
                        positive_face: true,
                        face_area_m2: dx * dy,
                        half_thickness_m: 0.5 * dz,
                        spin_potential_v: [0.0; 3],
                    });
                }
            }
            let desc = ResolvedFdmMultilayerTier2SpinTransportIR {
                descriptor_schema: "fdm_multilayer_tier2_spin_transport.v1".to_string(),
                charge_definition: dummy_charge_def(),
                time_envelope: None,
                layers: vec![ResolvedFdmMultilayerTier2LayerIR {
                    object_id: "fm".to_string(),
                    name: "fm".to_string(),
                    magnetic_layer_index: Some(0),
                    grid_cells: [nx, ny, nz],
                    origin_m: [0.0, 0.0, 0.0],
                    cell_size_m: [dx, dy, dz],
                    active_mask: vec![true; count],
                    cell_materials: vec![fm_mat; count],
                }],
                mixing_interfaces: Vec::new(),
                transparent_interfaces: Vec::new(),
                tunnel_interfaces: Vec::new(),
                charge_dirichlet_faces: c_bcs,
                spin_dirichlet_faces: s_bcs,
                gamma_e_rad_per_s_t: gamma_e,
                linear_rel_tol: 1.0e-12,
                linear_max_iters: 2000,
                apply_torque_in_rk: true,
                resolved_solver: "fdm_multilayer_tier2_gmres_line_cpu_v1".to_string(),
                stage_coupling: "fdm_multilayer_tier2_native_stage_coupled.v1".to_string(),
            };
            let mut solver = MultilayerTier2SpinTransportSolver::new(desc, vec![count]).unwrap();
            let sol = solver.evaluate(&[vec![m_fm; count]], 1.0).unwrap();
            let mut max_phi_diff = 0.0_f64;
            let mut max_mu_diff = 0.0_f64;
            let mut max_tg_diff = 0.0_f64;
            for cid in 0..count {
                max_phi_diff = max_phi_diff.max((sol.potential_v_per_layer[0][cid] - ref_sol.potential_volts[cid]).abs());
                for c in 0..3 {
                    max_mu_diff = max_mu_diff.max((sol.mu_s_v_per_layer[0][cid][c] - ref_sol.spin_potential_volts[cid][c]).abs());
                    max_tg_diff = max_tg_diff.max((sol.magnetic_layer_torque_g_per_s[0][cid][c] - ref_sol.transport_gilbert_torque_per_s[cid][c]).abs());
                }
            }
            let max_tg_ref = ref_sol
                .transport_gilbert_torque_per_s
                .iter()
                .flatten()
                .map(|v| v.abs())
                .fold(0.0_f64, f64::max)
                .max(1.0);
            assert!(max_phi_diff < 1.0e-10, "3D FM phi diff={max_phi_diff}");
            assert!(max_mu_diff < 1.0e-10, "3D FM mu diff={max_mu_diff}");
            assert!(max_tg_diff / max_tg_ref < 1.0e-10, "3D FM torque rel diff={}", max_tg_diff / max_tg_ref);
            assert!(sol.telemetry.torque_balance_rel_error < 1.0e-12);
        }

        // 2. Uniform-dz Pt | MixingConductance + SML | FM bilayer (1x1x(2+2))
        let nx = 1usize;
        let ny = 1usize;
        let nz_pt = 2usize;
        let nz_fm = 2usize;
        let nz_tot = nz_pt + nz_fm;
        let grid = GridShape::new(nx, ny, nz_tot).unwrap();

        let mat_pt = ReciprocalConstitutiveMaterial {
            sigma_s_per_m: 5.0e6,
            sigma_spin_s_per_m: 4.5e6,
            sigma_parallel_s_per_m: 5.0e6,
            sigma_perpendicular_s_per_m: 5.0e6,
            sigma_ahe_s_per_m: 0.0,
            polarization: 0.0,
            spin_hall_angle: 0.14,
        };
        let mat_fm = ReciprocalConstitutiveMaterial {
            sigma_s_per_m: 2.0e6,
            sigma_spin_s_per_m: 1.8e6,
            sigma_parallel_s_per_m: 2.2e6,
            sigma_perpendicular_s_per_m: 1.9e6,
            sigma_ahe_s_per_m: 0.05e6,
            polarization: 0.4,
            spin_hall_angle: 0.0,
        };
        let react_pt = SpinReactionLengths {
            spin_flip_m: Some(3.0e-9),
            exchange_m: None,
            dephasing_m: None,
        };
        let react_fm = SpinReactionLengths {
            spin_flip_m: Some(10.0e-9),
            exchange_m: Some(1.5e-9),
            dephasing_m: Some(2.0e-9),
        };
        let m_fm = [0.6, 0.0, 0.8];
        let count_ref = nx * ny * nz_tot;
        let mut mag_mask = vec![false; count_ref];
        let mut recs = Vec::with_capacity(count_ref);
        let mut mags = vec![[0.0; 3]; count_ref];
        let mut reacts = Vec::with_capacity(count_ref);
        let mut rids = Vec::with_capacity(count_ref);
        let mut torque_target = vec![false; count_ref];
        let ms_fm = 1.0e6;
        let mut ms_ref = vec![0.0; count_ref];

        for z in 0..nz_tot {
            for y in 0..ny {
                for x in 0..nx {
                    let cid = x + nx * (y + ny * z);
                    if z < nz_pt {
                        recs.push(mat_pt);
                        reacts.push(react_pt);
                        rids.push(0);
                    } else {
                        mag_mask[cid] = true;
                        recs.push(mat_fm);
                        mags[cid] = m_fm;
                        reacts.push(react_fm);
                        rids.push(1);
                        torque_target[cid] = true;
                        ms_ref[cid] = ms_fm;
                    }
                }
            }
        }
        let sml_law = SpinMemoryLossReservoirLaw {
            g_n_s_per_m2: 1.2e14,
            g_f_s_per_m2: 0.8e14,
            g_lattice_s_per_m2: 0.9e14,
        };
        let mut ifaces = Vec::new();
        for y in 0..ny {
            for x in 0..nx {
                let nc = x + nx * (y + ny * (nz_pt - 1));
                let fc = x + nx * (y + ny * nz_pt);
                ifaces.push(OrientedSpinInterface {
                    face: StructuredSpinFace {
                        axis: 2,
                        negative_cell: nc,
                        positive_cell: fc,
                    },
                    from_cell: nc,
                    to_cell: fc,
                    law: SpinInterfaceLaw::MixingConductance {
                        g_up_s_per_m2: 1.5e14,
                        g_down_s_per_m2: 0.5e14,
                        g_r_s_per_m2: 4.0e14,
                        g_i_s_per_m2: 0.6e14,
                        g_sml_s_per_m2: 0.0,
                        sml_reservoir: Some(sml_law),
                        magnetization: m_fm,
                    },
                });
            }
        }
        let ref_prob = CoupledChargeSpinProblem::new(
            grid,
            CellSize { dx, dy, dz },
            CoupledChargeSpinMaterialFields {
                magnetic_active_mask: mag_mask,
                reciprocal: recs,
                magnetization: mags,
                reactions: reacts,
            },
            None,
            CoupledChargeSpinBoundaryConditions {
                charge: ChargeBoundaryConditions {
                    z_min: ChargeBoundaryCondition::Voltage(0.05),
                    z_max: ChargeBoundaryCondition::Voltage(0.0),
                    ..Default::default()
                },
                spin: SpinBoundaryConditions {
                    z_min: SpinBoundaryCondition::SpecifiedPotential([1.0e-3, 0.0, 0.0]),
                    z_max: SpinBoundaryCondition::SpinSink,
                    ..Default::default()
                },
            },
        )
        .unwrap()
        .with_interfaces(rids, ifaces)
        .unwrap()
        .with_torque_targets(SpinTorqueTargets {
            target_cells: torque_target,
            saturation_magnetization_a_per_m: ms_ref,
            gamma_e_rad_per_s_t: gamma_e,
        })
        .unwrap();
        let ref_sol = ref_prob
            .solve(
                CoupledChargeSpinSolverConfig {
                    relative_tolerance: 1.0e-13,
                    absolute_tolerance: 1.0e-18,
                    relative_update_tolerance: 1.0e-12,
                    ..Default::default()
                },
                None,
            )
            .expect("single-grid reference M2 solve must succeed");

        // Now build identical 2-layer stack in MultilayerTier2SpinTransportSolver
        let n_sub = nx * ny * nz_pt;
        let pt_mat = ResolvedFdmMultilayerTier2CellMaterialIR {
            sigma_spm: mat_pt.sigma_s_per_m,
            sigma_parallel_spm: mat_pt.sigma_parallel_s_per_m,
            sigma_perpendicular_spm: mat_pt.sigma_perpendicular_s_per_m,
            sigma_ahe_spm: 0.0,
            sigma_s_spm: mat_pt.sigma_spin_s_per_m,
            polarization_p: 0.0,
            theta_sh: mat_pt.spin_hall_angle,
            inv_2_lambda_sf_sq: 0.5 / (3.0e-9_f64.powi(2)),
            inv_2_lambda_j_sq: 0.0,
            inv_2_lambda_phi_sq: 0.0,
            ms_apm: 0.0,
            is_magnetic: false,
            is_torque_target: false,
        };
        let fm_mat = ResolvedFdmMultilayerTier2CellMaterialIR {
            sigma_spm: mat_fm.sigma_s_per_m,
            sigma_parallel_spm: mat_fm.sigma_parallel_s_per_m,
            sigma_perpendicular_spm: mat_fm.sigma_perpendicular_s_per_m,
            sigma_ahe_spm: mat_fm.sigma_ahe_s_per_m,
            sigma_s_spm: mat_fm.sigma_spin_s_per_m,
            polarization_p: mat_fm.polarization,
            theta_sh: 0.0,
            inv_2_lambda_sf_sq: 0.5 / (10.0e-9_f64.powi(2)),
            inv_2_lambda_j_sq: 0.5 / (1.5e-9_f64.powi(2)),
            inv_2_lambda_phi_sq: 0.5 / (2.0e-9_f64.powi(2)),
            ms_apm: ms_fm,
            is_magnetic: true,
            is_torque_target: true,
        };
        let mut n_cids = Vec::new();
        let mut f_cids = Vec::new();
        let mut areas = Vec::new();
        let mut c_bcs = Vec::new();
        let mut s_bcs = Vec::new();
        for y in 0..ny {
            for x in 0..nx {
                let c_top_n = (x + nx * (y + ny * (nz_pt - 1))) as u32;
                let c_bot_f = (x + nx * y) as u32;
                n_cids.push(c_top_n);
                f_cids.push(c_bot_f);
                areas.push(dx * dy);
                let bot_id = (x + nx * y) as u32;
                let top_id = (x + nx * (y + ny * (nz_fm - 1))) as u32;
                c_bcs.push(ResolvedFdmMultilayerTier2ChargeDirichletFaceIR {
                    layer_index: 0,
                    cell_id: bot_id,
                    axis: 2,
                    positive_face: false,
                    face_area_m2: dx * dy,
                    half_thickness_m: 0.5 * dz,
                    potential_v: 0.05,
                });
                c_bcs.push(ResolvedFdmMultilayerTier2ChargeDirichletFaceIR {
                    layer_index: 1,
                    cell_id: top_id,
                    axis: 2,
                    positive_face: true,
                    face_area_m2: dx * dy,
                    half_thickness_m: 0.5 * dz,
                    potential_v: 0.0,
                });
                s_bcs.push(ResolvedFdmMultilayerTier2SpinDirichletFaceIR {
                    layer_index: 0,
                    cell_id: bot_id,
                    axis: 2,
                    positive_face: false,
                    face_area_m2: dx * dy,
                    half_thickness_m: 0.5 * dz,
                    spin_potential_v: [1.0e-3, 0.0, 0.0],
                });
                s_bcs.push(ResolvedFdmMultilayerTier2SpinDirichletFaceIR {
                    layer_index: 1,
                    cell_id: top_id,
                    axis: 2,
                    positive_face: true,
                    face_area_m2: dx * dy,
                    half_thickness_m: 0.5 * dz,
                    spin_potential_v: [0.0; 3],
                });
            }
        }
        let desc = ResolvedFdmMultilayerTier2SpinTransportIR {
            descriptor_schema: "fdm_multilayer_tier2_spin_transport.v1".to_string(),
            charge_definition: dummy_charge_def(),
            time_envelope: None,
            layers: vec![
                ResolvedFdmMultilayerTier2LayerIR {
                    object_id: "pt".to_string(),
                    name: "pt".to_string(),
                    magnetic_layer_index: None,
                    grid_cells: [nx, ny, nz_pt],
                    origin_m: [0.0, 0.0, 0.0],
                    cell_size_m: [dx, dy, dz],
                    active_mask: vec![true; n_sub],
                    cell_materials: vec![pt_mat; n_sub],
                },
                ResolvedFdmMultilayerTier2LayerIR {
                    object_id: "fm".to_string(),
                    name: "fm".to_string(),
                    magnetic_layer_index: Some(0),
                    grid_cells: [nx, ny, nz_fm],
                    origin_m: [0.0, 0.0, (nz_pt as f64) * dz],
                    cell_size_m: [dx, dy, dz],
                    active_mask: vec![true; n_sub],
                    cell_materials: vec![fm_mat; n_sub],
                },
            ],
            mixing_interfaces: vec![ResolvedFdmMultilayerTier2MixingInterfaceIR {
                id: "mix".to_string(),
                normal_layer_index: 0,
                ferromagnet_layer_index: 1,
                normal_cell_ids: n_cids,
                ferromagnet_cell_ids: f_cids,
                face_areas_m2: areas,
                normal_n_to_f: [0.0, 0.0, 1.0],
                g_up_spm2: 1.5e14,
                g_down_spm2: 0.5e14,
                g_r_spm2: 4.0e14,
                g_i_spm2: 0.6e14,
                spin_memory_loss: Some(SpinMemoryLossReservoirIR {
                    g_n_spm2: 1.2e14,
                    g_f_spm2: 0.8e14,
                    g_lattice_spm2: 0.9e14,
                    formula_version: "sml_reservoir.fullmag.v2".to_string(),
                }),
                is_torque_target_f: true,
            }],
            transparent_interfaces: Vec::new(),
            tunnel_interfaces: Vec::new(),
            charge_dirichlet_faces: c_bcs,
            spin_dirichlet_faces: s_bcs,
            gamma_e_rad_per_s_t: gamma_e,
            linear_rel_tol: 1.0e-12,
            linear_max_iters: 2000,
            apply_torque_in_rk: true,
            resolved_solver: "fdm_multilayer_tier2_gmres_line_cpu_v1".to_string(),
            stage_coupling: "fdm_multilayer_tier2_native_stage_coupled.v1".to_string(),
        };
        let mut solver = MultilayerTier2SpinTransportSolver::new(desc, vec![n_sub]).unwrap();
        let sol = solver.evaluate(&[vec![m_fm; n_sub]], 1.0).unwrap();

        let mut max_phi_diff = 0.0_f64;
        let mut max_mu_diff = 0.0_f64;
        let mut max_tg_diff = 0.0_f64;
        for z in 0..nz_tot {
            for y in 0..ny {
                for x in 0..nx {
                    let g_cid = x + nx * (y + ny * z);
                    let (li, lc) = if z < nz_pt {
                        (0, x + nx * (y + ny * z))
                    } else {
                        (1, x + nx * (y + ny * (z - nz_pt)))
                    };
                    max_phi_diff =
                        max_phi_diff.max((sol.potential_v_per_layer[li][lc] - ref_sol.potential_volts[g_cid]).abs());
                    for c in 0..3 {
                        max_mu_diff = max_mu_diff.max(
                            (sol.mu_s_v_per_layer[li][lc][c] - ref_sol.spin_potential_volts[g_cid][c]).abs(),
                        );
                    }
                    if z >= nz_pt {
                        for c in 0..3 {
                            max_tg_diff = max_tg_diff.max(
                                (sol.magnetic_layer_torque_g_per_s[0][lc][c]
                                    - ref_sol.transport_gilbert_torque_per_s[g_cid][c])
                                    .abs(),
                            );
                        }
                    }
                }
            }
        }
        let max_tg_ref = ref_sol
            .transport_gilbert_torque_per_s
            .iter()
            .flatten()
            .map(|v| v.abs())
            .fold(0.0_f64, f64::max)
            .max(1.0);
        assert!(max_phi_diff < 1.0e-10, "phi diff={max_phi_diff}");
        assert!(max_mu_diff < 1.0e-10, "mu diff={max_mu_diff}");
        assert!(
            max_tg_diff / max_tg_ref < 1.0e-10,
            "torque rel diff={}",
            max_tg_diff / max_tg_ref
        );
        assert!(sol.telemetry.max_onsager_asymmetry < 1.0e-14);
        assert!(sol.telemetry.max_sml_flux_balance_err_a < 1.0e-13);
        assert!(sol.telemetry.total_sml_power_w >= 0.0);
        assert!(sol.telemetry.torque_balance_rel_error < 1.0e-12);
    }

    #[test]
    fn unequal_dz_nm_fm_and_pmtj_tunnel_barrier_tmr_and_snapshot() {
        let dx = 4.0e-9;
        let dy = 4.0e-9;
        let dz_pt = 0.5e-9;
        let dz_fm = 2.0e-9;
        let nx = 2usize;
        let ny = 2usize;
        let nz_pt = 4usize; // 2.0 nm
        let nz_fm = 2usize; // 4.0 nm
        let gamma_e = 2.211e5 / (4.0 * std::f64::consts::PI * 1.0e-7);

        let pt_mat = ResolvedFdmMultilayerTier2CellMaterialIR {
            sigma_spm: 5.0e6,
            sigma_parallel_spm: 5.0e6,
            sigma_perpendicular_spm: 5.0e6,
            sigma_ahe_spm: 0.0,
            sigma_s_spm: 4.5e6,
            polarization_p: 0.0,
            theta_sh: 0.12,
            inv_2_lambda_sf_sq: 0.5 / (3.0e-9_f64.powi(2)),
            inv_2_lambda_j_sq: 0.0,
            inv_2_lambda_phi_sq: 0.0,
            ms_apm: 0.0,
            is_magnetic: false,
            is_torque_target: false,
        };
        let fm_mat = ResolvedFdmMultilayerTier2CellMaterialIR {
            sigma_spm: 2.0e6,
            sigma_parallel_spm: 2.2e6,
            sigma_perpendicular_spm: 1.9e6,
            sigma_ahe_spm: 0.0,
            sigma_s_spm: 1.8e6,
            polarization_p: 0.4,
            theta_sh: 0.0,
            inv_2_lambda_sf_sq: 0.5 / (10.0e-9_f64.powi(2)),
            inv_2_lambda_j_sq: 0.5 / (1.5e-9_f64.powi(2)),
            inv_2_lambda_phi_sq: 0.5 / (2.0e-9_f64.powi(2)),
            ms_apm: 1.0e6,
            is_magnetic: true,
            is_torque_target: true,
        };

        let mut c_bcs = Vec::new();
        let mut s_bcs = Vec::new();
        let mut m_ids = Vec::new();
        let mut p_ids = Vec::new();
        let mut areas = Vec::new();
        for y in 0..ny {
            for x in 0..nx {
                let bot = (x + nx * y) as u32;
                let pt_top = (x + nx * (y + ny * (nz_pt - 1))) as u32;
                let fm_bot = (x + nx * y) as u32;
                let top = (x + nx * (y + ny * (nz_fm - 1))) as u32;
                m_ids.push(pt_top);
                p_ids.push(fm_bot);
                areas.push(dx * dy);
                c_bcs.push(ResolvedFdmMultilayerTier2ChargeDirichletFaceIR {
                    layer_index: 0,
                    cell_id: bot,
                    axis: 2,
                    positive_face: false,
                    face_area_m2: dx * dy,
                    half_thickness_m: 0.5 * dz_pt,
                    potential_v: 0.04,
                });
                c_bcs.push(ResolvedFdmMultilayerTier2ChargeDirichletFaceIR {
                    layer_index: 1,
                    cell_id: top,
                    axis: 2,
                    positive_face: true,
                    face_area_m2: dx * dy,
                    half_thickness_m: 0.5 * dz_fm,
                    potential_v: 0.0,
                });
                s_bcs.push(ResolvedFdmMultilayerTier2SpinDirichletFaceIR {
                    layer_index: 0,
                    cell_id: bot,
                    axis: 2,
                    positive_face: false,
                    face_area_m2: dx * dy,
                    half_thickness_m: 0.5 * dz_pt,
                    spin_potential_v: [0.0; 3],
                });
                s_bcs.push(ResolvedFdmMultilayerTier2SpinDirichletFaceIR {
                    layer_index: 1,
                    cell_id: top,
                    axis: 2,
                    positive_face: true,
                    face_area_m2: dx * dy,
                    half_thickness_m: 0.5 * dz_fm,
                    spin_potential_v: [0.0; 3],
                });
            }
        }
        let n_pt = nx * ny * nz_pt;
        let n_fm = nx * ny * nz_fm;
        let desc = ResolvedFdmMultilayerTier2SpinTransportIR {
            descriptor_schema: "fdm_multilayer_tier2_spin_transport.v1".to_string(),
            charge_definition: dummy_charge_def(),
            time_envelope: None,
            layers: vec![
                ResolvedFdmMultilayerTier2LayerIR {
                    object_id: "pt".to_string(),
                    name: "pt".to_string(),
                    magnetic_layer_index: None,
                    grid_cells: [nx, ny, nz_pt],
                    origin_m: [0.0, 0.0, 0.0],
                    cell_size_m: [dx, dy, dz_pt],
                    active_mask: vec![true; n_pt],
                    cell_materials: vec![pt_mat; n_pt],
                },
                ResolvedFdmMultilayerTier2LayerIR {
                    object_id: "fm".to_string(),
                    name: "fm".to_string(),
                    magnetic_layer_index: Some(0),
                    grid_cells: [nx, ny, nz_fm],
                    origin_m: [0.0, 0.0, (nz_pt as f64) * dz_pt],
                    cell_size_m: [dx, dy, dz_fm],
                    active_mask: vec![true; n_fm],
                    cell_materials: vec![fm_mat; n_fm],
                },
            ],
            mixing_interfaces: vec![ResolvedFdmMultilayerTier2MixingInterfaceIR {
                id: "mix".to_string(),
                normal_layer_index: 0,
                ferromagnet_layer_index: 1,
                normal_cell_ids: m_ids.clone(),
                ferromagnet_cell_ids: p_ids.clone(),
                face_areas_m2: areas.clone(),
                normal_n_to_f: [0.0, 0.0, 1.0],
                g_up_spm2: 1.8e14,
                g_down_spm2: 0.6e14,
                g_r_spm2: 4.2e14,
                g_i_spm2: 0.5e14,
                spin_memory_loss: Some(SpinMemoryLossReservoirIR {
                    g_n_spm2: 1.0e14,
                    g_f_spm2: 0.9e14,
                    g_lattice_spm2: 0.8e14,
                    formula_version: "sml_reservoir.fullmag.v2".to_string(),
                }),
                is_torque_target_f: true,
            }],
            transparent_interfaces: Vec::new(),
            tunnel_interfaces: Vec::new(),
            charge_dirichlet_faces: c_bcs.clone(),
            spin_dirichlet_faces: s_bcs.clone(),
            gamma_e_rad_per_s_t: gamma_e,
            linear_rel_tol: 1.0e-12,
            linear_max_iters: 2000,
            apply_torque_in_rk: true,
            resolved_solver: "fdm_multilayer_tier2_gmres_line_cpu_v1".to_string(),
            stage_coupling: "fdm_multilayer_tier2_native_stage_coupled.v1".to_string(),
        };
        let mut solver = MultilayerTier2SpinTransportSolver::new(desc, vec![n_fm]).unwrap();
        let sol = solver.evaluate(&[vec![[1.0, 0.0, 0.0]; n_fm]], 1.0).unwrap();
        assert!(sol.telemetry.total_charge_current_a > 0.0);
        assert!(sol.telemetry.max_torque_per_s > 0.0);
        assert!(sol.telemetry.max_onsager_asymmetry < 1.0e-14);
        assert!(sol.telemetry.max_sml_flux_balance_err_a < 1.0e-13);
        assert!(sol.telemetry.torque_balance_rel_error < 1.0e-12);
        // Verify envelope scaling scales linear fields/currents by 2x
        let snap = solver.snapshot_state();
        let sol2 = solver.evaluate(&[vec![[1.0, 0.0, 0.0]; n_fm]], 2.0).unwrap();
        assert!(
            (sol2.telemetry.total_charge_current_a - 2.0 * sol.telemetry.total_charge_current_a).abs()
                / sol2.telemetry.total_charge_current_a.abs()
                < 1.0e-11
        );
        solver.restore_state(&snap).unwrap();
        assert_eq!(solver.snapshot_state(), snap);

        // Now test unequal-dz p-MTJ (RL | MgO BrokenH1Robin | FL) TMR P > AP & polarized > insulating difference
        let rl_mat = fm_mat;
        let mut c_mtj = Vec::new();
        let mut s_mtj = Vec::new();
        let mut t_m = Vec::new();
        let mut t_p = Vec::new();
        let dz_rl = 1.0e-9;
        let dz_fl = 0.5e-9;
        for y in 0..ny {
            for x in 0..nx {
                let c0 = (x + nx * y) as u32;
                let c_top = (x + nx * (y + ny * 1)) as u32;
                t_m.push(c_top);
                t_p.push(c0);
                c_mtj.push(ResolvedFdmMultilayerTier2ChargeDirichletFaceIR {
                    layer_index: 0,
                    cell_id: c0,
                    axis: 2,
                    positive_face: false,
                    face_area_m2: dx * dy,
                    half_thickness_m: 0.5 * dz_rl,
                    potential_v: 0.05,
                });
                c_mtj.push(ResolvedFdmMultilayerTier2ChargeDirichletFaceIR {
                    layer_index: 1,
                    cell_id: c_top,
                    axis: 2,
                    positive_face: true,
                    face_area_m2: dx * dy,
                    half_thickness_m: 0.5 * dz_fl,
                    potential_v: 0.0,
                });
                s_mtj.push(ResolvedFdmMultilayerTier2SpinDirichletFaceIR {
                    layer_index: 0,
                    cell_id: c0,
                    axis: 2,
                    positive_face: false,
                    face_area_m2: dx * dy,
                    half_thickness_m: 0.5 * dz_rl,
                    spin_potential_v: [0.0; 3],
                });
                s_mtj.push(ResolvedFdmMultilayerTier2SpinDirichletFaceIR {
                    layer_index: 1,
                    cell_id: c_top,
                    axis: 2,
                    positive_face: true,
                    face_area_m2: dx * dy,
                    half_thickness_m: 0.5 * dz_fl,
                    spin_potential_v: [0.0; 3],
                });
            }
        }
        let n_m2 = nx * ny * 2;
        let g_p = 1.0e11_f64;
        let tmr = 1.5_f64;
        let g_ap = g_p / (1.0 + tmr);
        let p_t = (tmr / (2.0 + tmr)).sqrt();
        let mtj_desc = ResolvedFdmMultilayerTier2SpinTransportIR {
            descriptor_schema: "fdm_multilayer_tier2_spin_transport.v1".to_string(),
            charge_definition: dummy_charge_def(),
            time_envelope: None,
            layers: vec![
                ResolvedFdmMultilayerTier2LayerIR {
                    object_id: "rl".to_string(),
                    name: "rl".to_string(),
                    magnetic_layer_index: Some(0),
                    grid_cells: [nx, ny, 2],
                    origin_m: [0.0, 0.0, 0.0],
                    cell_size_m: [dx, dy, dz_rl],
                    active_mask: vec![true; n_m2],
                    cell_materials: vec![
                        ResolvedFdmMultilayerTier2CellMaterialIR {
                            is_torque_target: false,
                            ..rl_mat
                        };
                        n_m2
                    ],
                },
                ResolvedFdmMultilayerTier2LayerIR {
                    object_id: "fl".to_string(),
                    name: "fl".to_string(),
                    magnetic_layer_index: Some(1),
                    grid_cells: [nx, ny, 2],
                    origin_m: [0.0, 0.0, 3.0e-9],
                    cell_size_m: [dx, dy, dz_fl],
                    active_mask: vec![true; n_m2],
                    cell_materials: vec![fm_mat; n_m2],
                },
            ],
            mixing_interfaces: Vec::new(),
            transparent_interfaces: Vec::new(),
            tunnel_interfaces: vec![ResolvedFdmMultilayerTier2TunnelInterfaceIR {
                id: "mgo".to_string(),
                minus_layer_index: 0,
                plus_layer_index: 1,
                minus_cell_ids: t_m,
                plus_cell_ids: t_p,
                face_areas_m2: areas,
                stack_normal_unit: [0.0, 0.0, 1.0],
                g_p_spm2: g_p,
                g_ap_spm2: g_ap,
                spin_coupling_mode: ResolvedFemTier2TunnelSpinCouplingIR::Polarized,
                polarization_t: p_t,
            }],
            charge_dirichlet_faces: c_mtj,
            spin_dirichlet_faces: s_mtj,
            gamma_e_rad_per_s_t: gamma_e,
            linear_rel_tol: 1.0e-12,
            linear_max_iters: 2000,
            apply_torque_in_rk: true,
            resolved_solver: "fdm_multilayer_tier2_gmres_line_cpu_v1".to_string(),
            stage_coupling: "fdm_multilayer_tier2_native_stage_coupled.v1".to_string(),
        };
        let mut mtj_solver = MultilayerTier2SpinTransportSolver::new(mtj_desc, vec![n_m2, n_m2]).unwrap();
        let sol_p = mtj_solver
            .evaluate(&[vec![[0.0, 0.0, 1.0]; n_m2], vec![[0.0, 0.0, 1.0]; n_m2]], 1.0)
            .unwrap();
        let sol_ap = mtj_solver
            .evaluate(&[vec![[0.0, 0.0, 1.0]; n_m2], vec![[0.0, 0.0, -1.0]; n_m2]], 1.0)
            .unwrap();
        let sol_ortho = mtj_solver
            .evaluate(&[vec![[0.0, 0.0, 1.0]; n_m2], vec![[1.0, 0.0, 0.0]; n_m2]], 1.0)
            .unwrap();
        assert!(sol_p.telemetry.total_charge_current_a > sol_ap.telemetry.total_charge_current_a);
        assert!(sol_ortho.telemetry.max_torque_per_s > 0.0);
        assert!(sol_ortho.telemetry.torque_balance_rel_error < 1.0e-12);
    }
}
