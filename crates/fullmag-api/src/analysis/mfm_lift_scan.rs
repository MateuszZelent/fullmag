//! Analytical dual-pass terrain-following MFM lift-scan kernel.
//!
//! Mirrors `packages/fullmag-py/src/fullmag/analysis/mfm.py` and implements
//! Section 2.5 (`eq-vdw-mfm-phase-signal` and `eq-vdw-mfm-kernel-and-tip`) of
//! `docs/physics/1070-strained-vdw-curvilinear-shells-thermodynamics-llb-and-mfm.md`.

use std::collections::HashMap;
use std::f64::consts::PI;

use fullmag_ir::FemCellTypeIR;
use fullmag_runner::FemMeshPayload;

pub const MU0: f64 = 4.0e-7 * PI;
pub const DEFAULT_MFM_LIFT_M: f64 = 40.0e-9;
pub const DEFAULT_MIN_CLEARANCE_M: f64 = 1.0e-12;
const INV_4PI: f64 = 1.0 / (4.0 * PI);
const BARY_TOL: f64 = 1.0e-9;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DipoleSource {
    pub position_m: [f64; 3],
    pub moment_am2: [f64; 3],
}

#[derive(Debug, Clone, PartialEq)]
pub enum MfmLiftScanError {
    InvalidInput(String),
    Collision(String),
    EmptySupport(String),
}

impl std::fmt::Display for MfmLiftScanError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidInput(msg) | Self::Collision(msg) | Self::EmptySupport(msg) => {
                f.write_str(msg)
            }
        }
    }
}

impl std::error::Error for MfmLiftScanError {}

#[derive(Debug, Clone)]
pub struct MfmKernelParams {
    pub lift_m: f64,
    pub tip_moment_am2: [f64; 3],
    pub tip_monopole_am: f64,
    pub cantilever_q_over_k: f64,
    pub pbc_periods_m: [Option<f64>; 2],
    pub pbc_images: [u32; 2],
    pub min_clearance_m: f64,
}

#[derive(Debug, Clone)]
pub struct MfmKernelEvaluation {
    pub scan_points_m: Vec<[f64; 3]>,
    pub top_surface_z_m: Vec<f64>,
    pub hz_apm: Vec<f64>,
    pub dhz_dz: Vec<f64>,
    pub d2hz_dz2: Vec<f64>,
    pub dfz_dz: Vec<f64>,
    pub phase_rad: Vec<f64>,
    pub phase_deg: Vec<f64>,
    pub phase_peak_to_peak_rad: f64,
    pub phase_peak_to_peak_deg: f64,
    pub min_clearance_m: f64,
    pub source_count: usize,
    pub active_source_count: usize,
}

pub fn validate_kernel_params(params: &MfmKernelParams) -> Result<(), MfmLiftScanError> {
    if !params.lift_m.is_finite() || params.lift_m <= 0.0 {
        return Err(MfmLiftScanError::Collision(format!(
            "lift_m must be finite and strictly positive (> 0), got {}",
            params.lift_m
        )));
    }
    if !params.cantilever_q_over_k.is_finite() || params.cantilever_q_over_k <= 0.0 {
        return Err(MfmLiftScanError::InvalidInput(format!(
            "cantilever_q_over_k must be finite and strictly positive, got {}",
            params.cantilever_q_over_k
        )));
    }
    if !params.tip_monopole_am.is_finite() {
        return Err(MfmLiftScanError::InvalidInput(
            "tip_monopole_Am must be finite".to_string(),
        ));
    }
    if params.tip_moment_am2.iter().any(|v| !v.is_finite()) {
        return Err(MfmLiftScanError::InvalidInput(
            "tip_moment_Am2 components must be finite".to_string(),
        ));
    }
    if !params.min_clearance_m.is_finite() || params.min_clearance_m <= 0.0 {
        return Err(MfmLiftScanError::InvalidInput(
            "min_clearance_m must be finite and positive".to_string(),
        ));
    }
    for (axis, period) in params.pbc_periods_m.iter().enumerate() {
        if let Some(p) = period {
            if !p.is_finite() || *p <= 0.0 {
                return Err(MfmLiftScanError::InvalidInput(format!(
                    "pbc_periods_m[{axis}] must be finite and strictly positive"
                )));
            }
        }
    }
    Ok(())
}

/// Evaluate analytical dipolar stray field, vertical derivatives, force gradient,
/// and cantilever phase shift along a terrain-following dual-pass scan surface
/// `r_scan(x, y) = (x, y, z_top(x, y) + lift_m)`.
pub fn evaluate_mfm_lift_scan(
    sources: &[DipoleSource],
    scan_xy_m: &[[f64; 2]],
    top_surface_z_m: &[f64],
    params: &MfmKernelParams,
) -> Result<MfmKernelEvaluation, MfmLiftScanError> {
    validate_kernel_params(params)?;
    if scan_xy_m.is_empty() {
        return Err(MfmLiftScanError::EmptySupport(
            "scan grid contains zero points".to_string(),
        ));
    }
    if scan_xy_m.len() != top_surface_z_m.len() {
        return Err(MfmLiftScanError::InvalidInput(
            "scan_xy_m and top_surface_z_m lengths must match".to_string(),
        ));
    }

    let n_scan = scan_xy_m.len();
    let mut scan_points_m = Vec::with_capacity(n_scan);
    let mut min_clearance = f64::INFINITY;
    for (&[x, y], &z_top) in scan_xy_m.iter().zip(top_surface_z_m.iter()) {
        if !x.is_finite() || !y.is_finite() || !z_top.is_finite() {
            return Err(MfmLiftScanError::InvalidInput(
                "scan coordinates and top_surface_z_m must be finite".to_string(),
            ));
        }
        let z_scan = z_top + params.lift_m;
        let clearance = z_scan - z_top;
        if clearance <= params.min_clearance_m {
            return Err(MfmLiftScanError::Collision(format!(
                "scan clearance {clearance:.3e} m violates minimum clearance {:.3e} m",
                params.min_clearance_m
            )));
        }
        min_clearance = min_clearance.min(clearance);
        scan_points_m.push([x, y, z_scan]);
    }

    let active_sources: Vec<DipoleSource> = sources
        .iter()
        .copied()
        .filter(|src| {
            src.position_m.iter().all(|v| v.is_finite())
                && src.moment_am2.iter().all(|v| v.is_finite())
                && (src.moment_am2[0] * src.moment_am2[0]
                    + src.moment_am2[1] * src.moment_am2[1]
                    + src.moment_am2[2] * src.moment_am2[2])
                    > 0.0
        })
        .collect();

    let mut hz_apm = vec![0.0_f64; n_scan];
    let mut dhz_dz = vec![0.0_f64; n_scan];
    let mut d2hz_dz2 = vec![0.0_f64; n_scan];
    let need_xy_second =
        params.tip_moment_am2[0].abs() > 0.0 || params.tip_moment_am2[1].abs() > 0.0;
    let mut d2hx_dz2 = if need_xy_second {
        vec![0.0_f64; n_scan]
    } else {
        Vec::new()
    };
    let mut d2hy_dz2 = if need_xy_second {
        vec![0.0_f64; n_scan]
    } else {
        Vec::new()
    };

    let ix_max: i32 = if params.pbc_periods_m[0].is_some() {
        params.pbc_images[0] as i32
    } else {
        0
    };
    let iy_max: i32 = if params.pbc_periods_m[1].is_some() {
        params.pbc_images[1] as i32
    } else {
        0
    };
    let lx = params.pbc_periods_m[0].unwrap_or(0.0);
    let ly = params.pbc_periods_m[1].unwrap_or(0.0);
    let min_r2 = params.min_clearance_m * params.min_clearance_m;

    for ix in -ix_max..=ix_max {
        let sx = (ix as f64) * lx;
        for iy in -iy_max..=iy_max {
            let sy = (iy as f64) * ly;
            for (scan_idx, scan_pt) in scan_points_m.iter().enumerate() {
                let mut acc_hz = 0.0_f64;
                let mut acc_dhz = 0.0_f64;
                let mut acc_d2hz = 0.0_f64;
                let mut acc_d2hx = 0.0_f64;
                let mut acc_d2hy = 0.0_f64;

                for src in &active_sources {
                    let rx = scan_pt[0] - (src.position_m[0] + sx);
                    let ry = scan_pt[1] - (src.position_m[1] + sy);
                    let rz = scan_pt[2] - src.position_m[2];
                    let r2 = rx * rx + ry * ry + rz * rz;
                    if r2 <= min_r2 {
                        return Err(MfmLiftScanError::Collision(format!(
                            "scan point {scan_idx} collides with magnetic dipole source (distance {:.3e} m <= {:.3e} m)",
                            r2.sqrt(),
                            params.min_clearance_m
                        )));
                    }
                    let inv_r = 1.0 / r2.sqrt();
                    let inv_r2 = inv_r * inv_r;
                    let inv_r3 = inv_r2 * inv_r;
                    let inv_r5 = inv_r3 * inv_r2;
                    let inv_r7 = inv_r5 * inv_r2;
                    let inv_r9 = inv_r7 * inv_r2;

                    let mx = src.moment_am2[0];
                    let my = src.moment_am2[1];
                    let mz = src.moment_am2[2];
                    let alpha = mx * rx + my * ry + mz * rz;
                    let rz2 = rz * rz;

                    acc_hz += 3.0 * alpha * rz * inv_r5 - mz * inv_r3;
                    acc_dhz += 3.0 * (2.0 * mz * rz + alpha) * inv_r5 - 15.0 * alpha * rz2 * inv_r7;
                    acc_d2hz += 9.0 * mz * inv_r5
                        - 15.0 * (3.0 * mz * rz2 + 3.0 * alpha * rz) * inv_r7
                        + 105.0 * alpha * rz2 * rz * inv_r9;

                    if need_xy_second {
                        acc_d2hx += 3.0 * mx * inv_r5
                            - 15.0 * (2.0 * mz * rx * rz + mx * rz2 + alpha * rx) * inv_r7
                            + 105.0 * alpha * rx * rz2 * inv_r9;
                        acc_d2hy += 3.0 * my * inv_r5
                            - 15.0 * (2.0 * mz * ry * rz + my * rz2 + alpha * ry) * inv_r7
                            + 105.0 * alpha * ry * rz2 * inv_r9;
                    }
                }

                hz_apm[scan_idx] += INV_4PI * acc_hz;
                dhz_dz[scan_idx] += INV_4PI * acc_dhz;
                d2hz_dz2[scan_idx] += INV_4PI * acc_d2hz;
                if need_xy_second {
                    d2hx_dz2[scan_idx] += INV_4PI * acc_d2hx;
                    d2hy_dz2[scan_idx] += INV_4PI * acc_d2hy;
                }
            }
        }
    }

    let mut dfz_dz = Vec::with_capacity(n_scan);
    let mut phase_rad = Vec::with_capacity(n_scan);
    let mut phase_deg = Vec::with_capacity(n_scan);
    let mut min_rad = f64::INFINITY;
    let mut max_rad = f64::NEG_INFINITY;
    let [mx_tip, my_tip, mz_tip] = params.tip_moment_am2;

    for i in 0..n_scan {
        let force_grad = if need_xy_second {
            MU0 * (params.tip_monopole_am * dhz_dz[i]
                + mx_tip * d2hx_dz2[i]
                + my_tip * d2hy_dz2[i]
                + mz_tip * d2hz_dz2[i])
        } else {
            MU0 * (params.tip_monopole_am * dhz_dz[i] + mz_tip * d2hz_dz2[i])
        };
        let phi_r = -params.cantilever_q_over_k * force_grad;
        let phi_d = phi_r.to_degrees();
        min_rad = min_rad.min(phi_r);
        max_rad = max_rad.max(phi_r);
        dfz_dz.push(force_grad);
        phase_rad.push(phi_r);
        phase_deg.push(phi_d);
    }

    let phase_peak_to_peak_rad = if n_scan > 0 && min_rad.is_finite() && max_rad.is_finite() {
        max_rad - min_rad
    } else {
        0.0
    };
    let phase_peak_to_peak_deg = phase_peak_to_peak_rad.to_degrees();

    Ok(MfmKernelEvaluation {
        scan_points_m,
        top_surface_z_m: top_surface_z_m.to_vec(),
        hz_apm,
        dhz_dz,
        d2hz_dz2,
        dfz_dz,
        phase_rad,
        phase_deg,
        phase_peak_to_peak_rad,
        phase_peak_to_peak_deg,
        min_clearance_m: if min_clearance.is_finite() {
            min_clearance
        } else {
            params.lift_m
        },
        source_count: sources.len(),
        active_source_count: active_sources.len(),
    })
}

pub struct ExtractedMagneticBody {
    pub sources: Vec<DipoleSource>,
    pub source_kind: &'static str,
    pub bounds_min: [f64; 3],
    pub bounds_max: [f64; 3],
    pub top_surface_evaluator: TopSurfaceModel,
}

pub enum TopSurfaceModel {
    FemTriangles {
        nodes: Vec<[f64; 3]>,
        triangles: Vec<[usize; 3]>,
        fallback_z_max: f64,
    },
    FdmColumns {
        origin_xy: [f64; 2],
        cell_size_xy: [f64; 2],
        nx: usize,
        ny: usize,
        column_top_z: Vec<Option<f64>>,
        fallback_z_max: f64,
    },
}

impl TopSurfaceModel {
    pub fn evaluate_z_top(&self, x: f64, y: f64) -> f64 {
        match self {
            Self::FemTriangles {
                nodes,
                triangles,
                fallback_z_max,
            } => {
                let mut best_z = f64::NEG_INFINITY;
                for &[a, b, c] in triangles {
                    let pa = nodes[a];
                    let pb = nodes[b];
                    let pc = nodes[c];
                    let min_x = pa[0].min(pb[0]).min(pc[0]) - BARY_TOL;
                    let max_x = pa[0].max(pb[0]).max(pc[0]) + BARY_TOL;
                    let min_y = pa[1].min(pb[1]).min(pc[1]) - BARY_TOL;
                    let max_y = pa[1].max(pb[1]).max(pc[1]) + BARY_TOL;
                    if x < min_x || x > max_x || y < min_y || y > max_y {
                        continue;
                    }
                    let denom =
                        (pb[1] - pc[1]) * (pa[0] - pc[0]) + (pc[0] - pb[0]) * (pa[1] - pc[1]);
                    if denom.abs() <= 1.0e-30 {
                        continue;
                    }
                    let w0 = ((pb[1] - pc[1]) * (x - pc[0]) + (pc[0] - pb[0]) * (y - pc[1])) / denom;
                    let w1 = ((pc[1] - pa[1]) * (x - pc[0]) + (pa[0] - pc[0]) * (y - pc[1])) / denom;
                    let w2 = 1.0 - w0 - w1;
                    if w0 >= -BARY_TOL && w1 >= -BARY_TOL && w2 >= -BARY_TOL {
                        let z = w0 * pa[2] + w1 * pb[2] + w2 * pc[2];
                        if z > best_z {
                            best_z = z;
                        }
                    }
                }
                if best_z.is_finite() {
                    best_z
                } else {
                    *fallback_z_max
                }
            }
            Self::FdmColumns {
                origin_xy,
                cell_size_xy,
                nx,
                ny,
                column_top_z,
                fallback_z_max,
            } => {
                if *nx == 0 || *ny == 0 || cell_size_xy[0] <= 0.0 || cell_size_xy[1] <= 0.0 {
                    return *fallback_z_max;
                }
                let ix = ((x - origin_xy[0]) / cell_size_xy[0])
                    .floor()
                    .clamp(0.0, (*nx - 1) as f64) as usize;
                let iy = ((y - origin_xy[1]) / cell_size_xy[1])
                    .floor()
                    .clamp(0.0, (*ny - 1) as f64) as usize;
                column_top_z[iy * *nx + ix].unwrap_or(*fallback_z_max)
            }
        }
    }
}

fn tet_volume(p0: [f64; 3], p1: [f64; 3], p2: [f64; 3], p3: [f64; 3]) -> f64 {
    let e1 = [p1[0] - p0[0], p1[1] - p0[1], p1[2] - p0[2]];
    let e2 = [p2[0] - p0[0], p2[1] - p0[1], p2[2] - p0[2]];
    let e3 = [p3[0] - p0[0], p3[1] - p0[1], p3[2] - p0[2]];
    let cross = [
        e2[1] * e3[2] - e2[2] * e3[1],
        e2[2] * e3[0] - e2[0] * e3[2],
        e2[0] * e3[1] - e2[1] * e3[0],
    ];
    (e1[0] * cross[0] + e1[1] * cross[1] + e1[2] * cross[2]).abs() / 6.0
}

fn expand_cell_tets(cell_type: FemCellTypeIR, nodes: &[u32]) -> Vec<[usize; 4]> {
    match cell_type {
        FemCellTypeIR::Tet4 if nodes.len() == 4 => {
            vec![[
                nodes[0] as usize,
                nodes[1] as usize,
                nodes[2] as usize,
                nodes[3] as usize,
            ]]
        }
        FemCellTypeIR::Prism6 if nodes.len() == 6 => {
            let n = [
                nodes[0] as usize,
                nodes[1] as usize,
                nodes[2] as usize,
                nodes[3] as usize,
                nodes[4] as usize,
                nodes[5] as usize,
            ];
            vec![
                [n[0], n[1], n[2], n[3]],
                [n[1], n[2], n[3], n[4]],
                [n[2], n[3], n[4], n[5]],
            ]
        }
        FemCellTypeIR::Pyramid5 if nodes.len() == 5 => {
            let n = [
                nodes[0] as usize,
                nodes[1] as usize,
                nodes[2] as usize,
                nodes[3] as usize,
                nodes[4] as usize,
            ];
            vec![[n[0], n[1], n[2], n[4]], [n[0], n[2], n[3], n[4]]]
        }
        FemCellTypeIR::Hex8 if nodes.len() == 8 => {
            let n = [
                nodes[0] as usize,
                nodes[1] as usize,
                nodes[2] as usize,
                nodes[3] as usize,
                nodes[4] as usize,
                nodes[5] as usize,
                nodes[6] as usize,
                nodes[7] as usize,
            ];
            vec![
                [n[0], n[1], n[3], n[4]],
                [n[1], n[2], n[3], n[6]],
                [n[1], n[4], n[5], n[6]],
                [n[3], n[4], n[6], n[7]],
                [n[1], n[3], n[4], n[6]],
            ]
        }
        _ => Vec::new(),
    }
}

fn is_air_mesh_part(role: &str, label: &str) -> bool {
    let r = role.to_ascii_lowercase();
    let l = label.to_ascii_lowercase();
    r.contains("air")
        || r.contains("vacuum")
        || l == "airbox"
        || l == "vacuum"
        || l == "air"
}

/// Extract element-integrated magnetic dipole sources and exterior top-surface
/// triangles from a FEM mesh + expanded nodal magnetization field.
pub fn extract_fem_magnetic_body(
    mesh: &FemMeshPayload,
    nodal_m: &[[f64; 3]],
    ms_default_apm: f64,
    object_id_filter: Option<&str>,
) -> Result<ExtractedMagneticBody, MfmLiftScanError> {
    if mesh.nodes.is_empty() || mesh.cells.is_empty() {
        return Err(MfmLiftScanError::EmptySupport(
            "FEM mesh has no nodes or cells".to_string(),
        ));
    }
    if nodal_m.len() != mesh.nodes.len() {
        return Err(MfmLiftScanError::InvalidInput(format!(
            "expanded nodal magnetization length ({}) does not match FEM node count ({})",
            nodal_m.len(),
            mesh.nodes.len()
        )));
    }

    let n_cells = mesh.cells.types.len();
    let mut cell_selected = vec![false; n_cells];
    let has_parts = !mesh.mesh_parts.is_empty();

    if has_parts {
        for part in &mesh.mesh_parts {
            if is_air_mesh_part(&part.role, &part.label) {
                continue;
            }
            if let Some(wanted) = object_id_filter {
                let matches_object = part.object_id.as_deref() == Some(wanted)
                    || part.geometry_id.as_deref() == Some(wanted)
                    || part.id == wanted
                    || part.label == wanted;
                if !matches_object {
                    continue;
                }
            }
            let start = part.element_start as usize;
            let end = (part.element_start as usize)
                .saturating_add(part.element_count as usize)
                .min(n_cells);
            for flag in &mut cell_selected[start..end] {
                *flag = true;
            }
        }
    } else {
        let has_positive_markers = mesh.element_markers.iter().any(|&m| m > 0);
        for (idx, flag) in cell_selected.iter_mut().enumerate() {
            *flag = if has_positive_markers {
                mesh.element_markers.get(idx).copied().unwrap_or(0) > 0
            } else {
                true
            };
        }
    }

    let mut sources = Vec::new();
    let mut face_counts: HashMap<[usize; 3], ([usize; 3], u32)> = HashMap::new();
    let mut bounds_min = [f64::INFINITY; 3];
    let mut bounds_max = [f64::NEG_INFINITY; 3];

    for cell in mesh.cells.iter() {
        if !cell_selected.get(cell.ordinal).copied().unwrap_or(false) {
            continue;
        }
        let tets = expand_cell_tets(cell.cell_type, cell.nodes);
        for tet in tets {
            if tet.iter().any(|&idx| idx >= mesh.nodes.len()) {
                continue;
            }
            let p0 = mesh.nodes[tet[0]];
            let p1 = mesh.nodes[tet[1]];
            let p2 = mesh.nodes[tet[2]];
            let p3 = mesh.nodes[tet[3]];
            let vol = tet_volume(p0, p1, p2, p3);
            if vol <= 0.0 || !vol.is_finite() {
                continue;
            }
            for &idx in &tet {
                let pt = mesh.nodes[idx];
                for axis in 0..3 {
                    bounds_min[axis] = bounds_min[axis].min(pt[axis]);
                    bounds_max[axis] = bounds_max[axis].max(pt[axis]);
                }
            }
            let centroid = [
                0.25 * (p0[0] + p1[0] + p2[0] + p3[0]),
                0.25 * (p0[1] + p1[1] + p2[1] + p3[1]),
                0.25 * (p0[2] + p1[2] + p2[2] + p3[2]),
            ];
            let m0 = nodal_m[tet[0]];
            let m1 = nodal_m[tet[1]];
            let m2 = nodal_m[tet[2]];
            let m3 = nodal_m[tet[3]];
            let m_avg = [
                0.25 * (m0[0] + m1[0] + m2[0] + m3[0]),
                0.25 * (m0[1] + m1[1] + m2[1] + m3[1]),
                0.25 * (m0[2] + m1[2] + m2[2] + m3[2]),
            ];
            let scale = ms_default_apm * vol;
            sources.push(DipoleSource {
                position_m: centroid,
                moment_am2: [m_avg[0] * scale, m_avg[1] * scale, m_avg[2] * scale],
            });

            let faces = [
                [tet[0], tet[1], tet[2]],
                [tet[0], tet[1], tet[3]],
                [tet[0], tet[2], tet[3]],
                [tet[1], tet[2], tet[3]],
            ];
            for face in faces {
                let mut key = face;
                key.sort_unstable();
                face_counts
                    .entry(key)
                    .and_modify(|(_, count)| *count += 1)
                    .or_insert((face, 1));
            }
        }
    }

    if sources.is_empty() {
        return Err(MfmLiftScanError::EmptySupport(
            "selected FEM magnetic body contains zero elements".to_string(),
        ));
    }

    let exterior_triangles: Vec<[usize; 3]> = face_counts
        .into_values()
        .filter_map(|(face, count)| (count == 1).then_some(face))
        .collect();

    Ok(ExtractedMagneticBody {
        sources,
        source_kind: "fem_element",
        bounds_min,
        bounds_max,
        top_surface_evaluator: TopSurfaceModel::FemTriangles {
            nodes: mesh.nodes.clone(),
            triangles: exterior_triangles,
            fallback_z_max: bounds_max[2],
        },
    })
}

/// Extract voxel dipole sources and per-column top surface `z_top(x, y)` from
/// an FDM structured magnetization grid `(nx, ny, nz)` (flattened in `z, y, x` order).
pub fn extract_fdm_magnetic_body(
    grid: [u32; 3],
    origin_m: [f64; 3],
    cell_size_m: [f64; 3],
    values: &[[f64; 3]],
    ms_default_apm: f64,
) -> Result<ExtractedMagneticBody, MfmLiftScanError> {
    let [nx, ny, nz] = [grid[0] as usize, grid[1] as usize, grid[2] as usize];
    let expected = nx
        .checked_mul(ny)
        .and_then(|v| v.checked_mul(nz))
        .unwrap_or(0);
    if expected == 0 || values.len() != expected {
        return Err(MfmLiftScanError::InvalidInput(format!(
            "FDM magnetization length ({}) does not match grid {nx}x{ny}x{nz}",
            values.len()
        )));
    }
    if cell_size_m.iter().any(|&d| !d.is_finite() || d <= 0.0) {
        return Err(MfmLiftScanError::InvalidInput(
            "FDM cell_size_m must be finite and strictly positive".to_string(),
        ));
    }

    let voxel_vol = cell_size_m[0] * cell_size_m[1] * cell_size_m[2];
    let scale = ms_default_apm * voxel_vol;
    let mut sources = Vec::new();
    let mut column_top_z = vec![None; nx * ny];
    let mut bounds_min = [f64::INFINITY; 3];
    let mut bounds_max = [f64::NEG_INFINITY; 3];

    for iz in 0..nz {
        let z_center = origin_m[2] + (iz as f64 + 0.5) * cell_size_m[2];
        let z_top = origin_m[2] + (iz as f64 + 1.0) * cell_size_m[2];
        let z_bot = origin_m[2] + (iz as f64) * cell_size_m[2];
        for iy in 0..ny {
            let y_center = origin_m[1] + (iy as f64 + 0.5) * cell_size_m[1];
            for ix in 0..nx {
                let idx = (iz * ny + iy) * nx + ix;
                let m = values[idx];
                let norm2 = m[0] * m[0] + m[1] * m[1] + m[2] * m[2];
                if norm2 <= 0.0 || !norm2.is_finite() {
                    continue;
                }
                let x_center = origin_m[0] + (ix as f64 + 0.5) * cell_size_m[0];
                sources.push(DipoleSource {
                    position_m: [x_center, y_center, z_center],
                    moment_am2: [m[0] * scale, m[1] * scale, m[2] * scale],
                });
                let col = iy * nx + ix;
                column_top_z[col] = Some(column_top_z[col].map_or(z_top, |prev: f64| prev.max(z_top)));
                bounds_min[0] = bounds_min[0].min(origin_m[0] + (ix as f64) * cell_size_m[0]);
                bounds_min[1] = bounds_min[1].min(origin_m[1] + (iy as f64) * cell_size_m[1]);
                bounds_min[2] = bounds_min[2].min(z_bot);
                bounds_max[0] = bounds_max[0].max(origin_m[0] + (ix as f64 + 1.0) * cell_size_m[0]);
                bounds_max[1] = bounds_max[1].max(origin_m[1] + (iy as f64 + 1.0) * cell_size_m[1]);
                bounds_max[2] = bounds_max[2].max(z_top);
            }
        }
    }

    if sources.is_empty() {
        return Err(MfmLiftScanError::EmptySupport(
            "FDM state contains zero active magnetized voxels".to_string(),
        ));
    }

    Ok(ExtractedMagneticBody {
        sources,
        source_kind: "fdm",
        bounds_min,
        bounds_max,
        top_surface_evaluator: TopSurfaceModel::FdmColumns {
            origin_xy: [origin_m[0], origin_m[1]],
            cell_size_xy: [cell_size_m[0], cell_size_m[1]],
            nx,
            ny,
            column_top_z,
            fallback_z_max: bounds_max[2],
        },
    })
}

/// Build a uniform 1D (`ny = 1`) or 2D (`ny > 1`) scan coordinate grid spanning
/// the magnetic body's `(x, y)` bounding box and sample `z_top(x, y)`.
pub fn build_terrain_following_scan_grid(
    body: &ExtractedMagneticBody,
    nx: u32,
    ny: u32,
) -> (Vec<[f64; 2]>, Vec<f64>) {
    let nx = nx.max(2) as usize;
    let ny = ny.max(1) as usize;
    let x0 = body.bounds_min[0];
    let x1 = body.bounds_max[0];
    let y0 = body.bounds_min[1];
    let y1 = body.bounds_max[1];
    let mut xy = Vec::with_capacity(nx * ny);
    let mut z_top = Vec::with_capacity(nx * ny);
    for iy in 0..ny {
        let y = if ny == 1 {
            0.5 * (y0 + y1)
        } else {
            y0 + (y1 - y0) * (iy as f64) / ((ny - 1) as f64)
        };
        for ix in 0..nx {
            let x = x0 + (x1 - x0) * (ix as f64) / ((nx - 1) as f64);
            xy.push([x, y]);
            z_top.push(body.top_surface_evaluator.evaluate_z_top(x, y));
        }
    }
    (xy, z_top)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn analytical_derivatives_match_central_finite_differences() {
        let sources = vec![
            DipoleSource {
                position_m: [10.0e-9, -5.0e-9, 2.0e-9],
                moment_am2: [1.2e-18, -0.7e-18, 2.5e-18],
            },
            DipoleSource {
                position_m: [-15.0e-9, 8.0e-9, -3.0e-9],
                moment_am2: [-0.4e-18, 1.1e-18, -1.9e-18],
            },
        ];
        let scan_xy = vec![[0.0, 0.0], [20.0e-9, 10.0e-9]];
        let z_top = vec![5.0e-9, 12.0e-9];
        let lift = 45.0e-9;
        let eps = 1.0e-12;

        let base = evaluate_mfm_lift_scan(
            &sources,
            &scan_xy,
            &z_top,
            &MfmKernelParams {
                lift_m: lift,
                tip_moment_am2: [0.3e-16, -0.2e-16, 1.0e-16],
                tip_monopole_am: 1.0e-10,
                cantilever_q_over_k: 1.0e3,
                pbc_periods_m: [None, None],
                pbc_images: [0, 0],
                min_clearance_m: DEFAULT_MIN_CLEARANCE_M,
            },
        )
        .expect("analytical scan should succeed");

        let plus = evaluate_mfm_lift_scan(
            &sources,
            &scan_xy,
            &z_top,
            &MfmKernelParams {
                lift_m: lift + eps,
                tip_moment_am2: [0.0, 0.0, 1.0e-16],
                tip_monopole_am: 0.0,
                cantilever_q_over_k: 1.0e3,
                pbc_periods_m: [None, None],
                pbc_images: [0, 0],
                min_clearance_m: DEFAULT_MIN_CLEARANCE_M,
            },
        )
        .unwrap();
        let minus = evaluate_mfm_lift_scan(
            &sources,
            &scan_xy,
            &z_top,
            &MfmKernelParams {
                lift_m: lift - eps,
                tip_moment_am2: [0.0, 0.0, 1.0e-16],
                tip_monopole_am: 0.0,
                cantilever_q_over_k: 1.0e3,
                pbc_periods_m: [None, None],
                pbc_images: [0, 0],
                min_clearance_m: DEFAULT_MIN_CLEARANCE_M,
            },
        )
        .unwrap();

        for i in 0..scan_xy.len() {
            let fd_dhz = (plus.hz_apm[i] - minus.hz_apm[i]) / (2.0 * eps);
            let fd_d2hz = (plus.dhz_dz[i] - minus.dhz_dz[i]) / (2.0 * eps);
            let rel_1 = (base.dhz_dz[i] - fd_dhz).abs() / fd_dhz.abs().max(1.0);
            let rel_2 = (base.d2hz_dz2[i] - fd_d2hz).abs() / fd_d2hz.abs().max(1.0);
            assert!(rel_1 < 1.0e-7, "dHz/dz relative error {rel_1}");
            assert!(rel_2 < 1.0e-7, "d2Hz/dz2 relative error {rel_2}");
        }
    }

    #[test]
    fn rejects_non_positive_lift_and_source_collision_fail_closed() {
        let sources = vec![DipoleSource {
            position_m: [0.0, 0.0, 40.0e-9],
            moment_am2: [0.0, 0.0, 1.0e-18],
        }];
        let err = evaluate_mfm_lift_scan(
            &sources,
            &[[0.0, 0.0]],
            &[0.0],
            &MfmKernelParams {
                lift_m: 0.0,
                tip_moment_am2: [0.0, 0.0, 1.0e-16],
                tip_monopole_am: 0.0,
                cantilever_q_over_k: 1.0e3,
                pbc_periods_m: [None, None],
                pbc_images: [0, 0],
                min_clearance_m: DEFAULT_MIN_CLEARANCE_M,
            },
        )
        .expect_err("zero lift must fail closed");
        assert!(matches!(err, MfmLiftScanError::Collision(_)));

        let collision = evaluate_mfm_lift_scan(
            &sources,
            &[[0.0, 0.0]],
            &[0.0],
            &MfmKernelParams {
                lift_m: 40.0e-9,
                tip_moment_am2: [0.0, 0.0, 1.0e-16],
                tip_monopole_am: 0.0,
                cantilever_q_over_k: 1.0e3,
                pbc_periods_m: [None, None],
                pbc_images: [0, 0],
                min_clearance_m: DEFAULT_MIN_CLEARANCE_M,
            },
        )
        .expect_err("scan point coincident with dipole must fail closed");
        assert!(matches!(collision, MfmLiftScanError::Collision(_)));
    }

    #[test]
    fn terrain_following_wrinkle_preserves_constant_lift_clearance() {
        let nx = 16;
        let dx = 20.0e-9;
        let mut sources = Vec::new();
        let mut scan_xy = Vec::new();
        let mut z_top = Vec::new();
        for i in 0..nx {
            let x = (i as f64 - 7.5) * dx;
            let h = 45.0e-9 * (-x * x / (2.0 * 60.0e-9 * 60.0e-9)).exp();
            sources.push(DipoleSource {
                position_m: [x, 0.0, h],
                moment_am2: [0.0, 0.0, 5.0e-18 * (x / (80.0e-9)).tanh()],
            });
            scan_xy.push([x, 0.0]);
            z_top.push(h + 5.0e-9);
        }
        let lift_m = 40.0e-9;
        let res = evaluate_mfm_lift_scan(
            &sources,
            &scan_xy,
            &z_top,
            &MfmKernelParams {
                lift_m,
                tip_moment_am2: [0.0, 0.0, 1.0e-16],
                tip_monopole_am: 0.0,
                cantilever_q_over_k: 1.0e3,
                pbc_periods_m: [None, Some(200.0e-9)],
                pbc_images: [0, 2],
                min_clearance_m: DEFAULT_MIN_CLEARANCE_M,
            },
        )
        .expect("terrain-following wrinkle scan should succeed");

        assert!((res.min_clearance_m - lift_m).abs() < 1.0e-18);
        assert!(res.phase_peak_to_peak_deg > 0.0);
        for (pt, &zt) in res.scan_points_m.iter().zip(res.top_surface_z_m.iter()) {
            assert!(((pt[2] - zt) - lift_m).abs() < 1.0e-18);
        }
    }
}
