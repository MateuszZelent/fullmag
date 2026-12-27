//! Native CPU Lagrange P2. Keep the mesh order and the full V+E state
//! through the ABI. Compact only the final response for publication.
use super::p2_magnetization_space;
use crate::types::RunError;
use fullmag_fem_sys::lagrange_p2 as ffi;
use fullmag_ir::{AirBoxConfigIR, MaterialIR, MeshIR, ResolvedFemDemagIR};
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};

const MU0: f64 = 4.0e-7 * std::f64::consts::PI;

fn invalid(message: impl Into<String>) -> RunError {
    RunError { message: message.into() }
}

pub(crate) struct Problem<'a> {
    pub mesh: &'a MeshIR,
    pub material: &'a MaterialIR,
    pub state: &'a [[f64; 3]],
    pub bias: Option<[f64; 3]>,
    pub gamma: f64,
    pub demag: Option<ResolvedFemDemagIR>,
    pub air: Option<&'a AirBoxConfigIR>,
    pub poisson_rtol: Option<f64>,
    pub drive: [f64; 3],
    pub hz: f64,
    pub tol: f64,
    pub max_steps: u64,
    pub rf_rtol: f64,
    pub refinements: u64,
    pub budget: u64,
}

pub(crate) struct Solution {
    pub m: Vec<[f64; 3]>,
    pub dm: Vec<[[f64; 2]; 3]>,
    pub stats: ffi::Diagnostics,
    pub report: serde_json::Value,
    pub snapshot: Option<SnapshotBinding>,
}

// The synchronous native solve borrows these exact xyz and Tet10 buffers.
// number() gathers the active subset in ascending order and solve() scatters
// back to the original V+E indices. Air is part of the final AoS domain.
pub(crate) struct SnapshotBinding {
    pub map: fullmag_quantities::fem_local_node_map::FemLocalNodeIndexMap,
    pub indexed_geometry_sha256: String,
}

fn snapshot_binding(
    mesh: &MeshIR,
    xyz: &[[f64; 3]],
    vertices: &[[u32; 4]],
    edges: &[[u32; 6]],
    submitted: &[[u32; 10]],
) -> Result<SnapshotBinding, RunError> {
    use fullmag_quantities::fem_local_node_map::{
        FemLocalNodeIndexMap, FEM_LOCAL_NODE_MAP_SCHEMA, MAX_FEM_LOCAL_NODE_MAP_NODES,
    };

    let n = xyz.len();
    let nv = mesh.nodes.len();
    if n > MAX_FEM_LOCAL_NODE_MAP_NODES || n <= nv || xyz[..nv] != mesh.nodes[..]
        || !mesh.periodic_node_pairs.is_empty() || !mesh.periodic_boundary_pairs.is_empty()
        || submitted.len() != mesh.cell_count() || submitted.len() != vertices.len()
        || submitted.len() != edges.len()
    {
        return Err(invalid("Invalid nonperiodic P2 snapshot space"));
    }
    // Use the canonical Tet4 vertices and MFEM's actual local edge numbers.
    // Reject a permutation, missing support, or conflicting repeated element DOF.
    let mut ids = vec![u32::MAX; n];
    for ((tet, edge), cell) in vertices.iter().zip(edges).zip(submitted) {
        for (&canonical, &native) in tet.iter().chain(edge).zip(cell) {
            if canonical != native || native as usize >= n {
                return Err(invalid("Lagrange P2 submitted ordering differs from MFEM"));
            }
            ids[canonical as usize] = native;
        }
    }
    let map = FemLocalNodeIndexMap {
        schema_version: FEM_LOCAL_NODE_MAP_SCHEMA.into(),
        local_node_count: n as u64,
        mfem_local_dof_count: n as u64,
        mfem_true_dof_count: n as u64,
        core_periodic_class_count: n as u64,
        core_periodic_map_revision: 0,
        local_node_to_core_class: ids.clone(),
        core_class_representatives: ids.clone(),
        canonical_node_to_mfem_local_dof: ids,
    };
    map.validate().map_err(invalid)?;
    // The existing receipt hashes the vertex/cell projection only. The P2
    // geometry and edge layout are bound separately by the state descriptor.
    let indexed_geometry_sha256 =
        fullmag_ir::native_indexed_geometry::fem_native_indexed_geometry_sha256(
            &xyz[..nv], &mesh.cells,
        ).map_err(invalid)?;
    Ok(SnapshotBinding { map, indexed_geometry_sha256 })
}


pub(crate) struct Observation {
    pub step: u64,
    pub torque: f64,
    pub residual: f64,
    pub mean: [f64; 3],
    pub energies: [f64; 3],
}

struct Control<'a> {
    interrupt: Option<&'a AtomicBool>,
    observe: &'a mut dyn FnMut(Observation) -> bool,
    stopped: bool,
    panicked: bool,
}

extern "C" fn cancel(user: *mut c_void) -> bool {
    // SAFETY: both callbacks run serially inside the synchronous solve below.
    let ctl = unsafe { &*user.cast::<Control<'_>>() };
    ctl.stopped || ctl.interrupt.is_some_and(|flag| flag.load(Ordering::Acquire))
}

extern "C" fn progress(
    user: *mut c_void, step: u32, torque: f64, residual: f64, mean: *const f64,
    exchange: f64, demag: f64, zeeman: f64,
) {
    // SAFETY: the native callback lends exactly three components, never retained.
    let ctl = unsafe { &mut *user.cast::<Control<'_>>() };
    let event = Observation {
        step: step.into(), torque, residual,
        mean: unsafe { *mean.cast::<[f64; 3]>() },
        energies: [exchange, demag, zeeman],
    };
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| (ctl.observe)(event))) {
        Ok(stop) => ctl.stopped |= stop,
        Err(_) => { ctl.panicked = true; ctl.stopped = true; }
    }
}

fn robin_beta(air: Option<&AirBoxConfigIR>, points: &[[f64; 3]]) -> Result<f64, RunError> {
    let factor = match air.and_then(|a| a.robin_beta_mode.as_deref()) {
        Some("legacy") => 1.,
        Some("dipole") | None => 2.,
        Some("user") => air.and_then(|a| a.robin_beta_factor).unwrap_or(f64::NAN),
        _ => return Err(invalid("Lagrange P2 needs constant Robin beta (dipole, legacy or user)")),
    };
    // Same radius as the nonperiodic Poisson airbox, half the longest span.
    let span = (0..3).map(|d| {
        let coords = points.iter().map(|p| p[d]);
        coords.clone().fold(f64::NEG_INFINITY, f64::max) - coords.fold(f64::INFINITY, f64::min)
    }).fold(0., f64::max);
    let beta = 2. * factor / span;
    if !(beta > 0. && beta.is_finite()) {
        return Err(invalid("Lagrange P2 requires finite positive Robin beta"));
    }
    Ok(beta)
}

pub(crate) fn solve(
    p: Problem<'_>,
    interrupt: Option<&AtomicBool>,
    observe: &mut dyn FnMut(Observation) -> bool,
) -> Result<Solution, RunError> {
    // SAFETY: the availability query takes no pointers.
    if unsafe { ffi::fullmag_fem_lagrange_available_v1() } != 1 {
        return Err(invalid("Lagrange P2 requires a CPU build with oneMKL. fallback=none"));
    }
    let mesh = p.mesh;
    mesh.validate_quadratic_geometry().map_err(invalid)?;
    let space = p2_magnetization_space(mesh)?;
    space.validate_state(p.state)?;
    let tet = mesh.require_tet4_elements().map_err(invalid)?;
    let tet10: Vec<[u32; 10]> = tet.iter().zip(&space.edge_dofs)
        .map(|(&[a,b,c,d], &[e,f,g,h,i,j])| [a,b,c,d,e,f,g,h,i,j]).collect();
    let magnetic: Vec<u8> = mesh.element_markers.iter().map(|&m| u8::from(m != 0)).collect();
    let n = space.coordinates.len();
    let dirichlet = match p.demag {
        Some(ResolvedFemDemagIR::PoissonDirichlet) => true,
        Some(ResolvedFemDemagIR::PoissonRobin) => false,
        _ => return Err(invalid("Lagrange P2 requires Poisson Dirichlet or Robin")),
    };
    let mut mask = vec![0_u8; n];
    let mut faces = Vec::<[u32; 6]>::new();
    let edges: HashMap<_,_> = space.edge_vertices.iter().enumerate()
        .map(|(i, &pair)| (pair, (space.vertex_count + i) as u32)).collect();
    let edge = |a: u32, b: u32| edges.get(&[a.min(b), a.max(b)]).copied()
        .ok_or_else(|| invalid("Exterior face has no P2 edge DOF"));
    let facets = mesh.require_tri3_boundary_faces().map_err(invalid)?;
    if facets.len() != mesh.facets.roles.len() || magnetic.len() != tet10.len() || tet10.len() != tet.len() {
        return Err(invalid("Incomplete P2 facet roles, markers or Tet10 map"));
    }
    for ([a,b,c], role) in facets.into_iter().zip(&mesh.facets.roles) {
        if *role != fullmag_ir::FemFacetRoleIR::Exterior { continue; }
        let tri = [a,b,c,edge(a,b)?,edge(a,c)?,edge(b,c)?];
        for id in tri { mask[id as usize] = 1; }
        if !dirichlet { faces.push(tri); }
    }
    drop(edges);
    if !mask.contains(&1) { return Err(invalid("Poisson P2 requires an exterior airbox boundary")); }
    let bias = p.bias.ok_or_else(|| invalid("Missing Lagrange P2 static field"))?;
    let mut control = Control { interrupt, observe, stopped: false, panicked: false };
    let req = ffi::Request {
        struct_size: std::mem::size_of::<ffi::Request>() as u32,
        max_steps: p.max_steps.try_into().map_err(|_| invalid("Newton max_steps exceeds u32"))?,
        max_refinements: p.refinements.try_into().map_err(|_| invalid("Refinements exceed u32"))?,
        nodes: n as u64, cells: tet10.len() as u64, exterior_faces: faces.len() as u64,
        budget_bytes: p.budget,
        xyz_m: space.coordinates.as_ptr().cast(), m: p.state.as_ptr().cast(),
        tet10: tet10.as_ptr().cast(), magnetic_cell: magnetic.as_ptr(),
        dirichlet: if dirichlet { mask.as_ptr() } else { std::ptr::null() },
        exterior_tri6: if dirichlet { std::ptr::null() } else { faces.as_ptr().cast() },
        robin_beta_per_m: if dirichlet { 0. } else { robin_beta(p.air, &space.coordinates)? },
        ms: p.material.saturation_magnetisation, exchange: p.material.exchange_stiffness,
        gamma_b: p.gamma / MU0, alpha: p.material.damping,
        bias_t: bias.map(|h| MU0*h), drive_t: p.drive.map(|h| MU0*h),
        frequency_hz: p.hz, torque_tolerance_apm: p.tol, rf_rtol: p.rf_rtol,
        poisson_rtol: p.poisson_rtol.unwrap_or(2e-12).min(2e-12),
        user: std::ptr::from_mut(&mut control).cast(), cancel: Some(cancel), progress: Some(progress),
    };
    let mut stats = ffi::Diagnostics {
        struct_size: std::mem::size_of::<ffi::Diagnostics>() as u32, ..Default::default()
    };
    let mut m = vec![[0.;3]; n];
    let mut dm = vec![[[0.0_f64; 2]; 3]; if p.hz > 0. { n } else { 0 }];
    let mut error = [0; 128];
    // SAFETY: lengths validated above, all input arrays remain live until return.
    // The ABI writes only n xyz values and (RF only) n complex xyz values.
    let status = unsafe {
        ffi::fullmag_fem_lagrange_solve_v1(&req, &mut stats, m.as_mut_ptr().cast(),
            dm.as_mut_ptr().cast(), error.as_mut_ptr())
    };
    if control.panicked { return Err(invalid("Lagrange P2 observation callback failed")); }
    if status != 0 {
        let message = error.iter().take_while(|&&c| c != 0).map(|&c| c as u8).collect::<Vec<_>>();
        return Err(invalid(format!("Lagrange P2 solve ({status}): {}. fallback=none",
            String::from_utf8_lossy(&message))));
    }
    space.validate_state(&m)?;
    if stats.active_nodes != space.active.iter().filter(|&&a| a).count() as u64
        || !stats.torque_apm.is_finite() || stats.torque_apm > p.tol
        || !stats.poisson_residual.is_finite() || stats.poisson_residual > req.poisson_rtol
        || !stats.static_residual.is_finite()
        || (p.hz > 0. && (!stats.rf_residual.is_finite() || stats.rf_residual > p.rf_rtol
            || dm.iter().flatten().flatten().any(|v| !v.is_finite())))
    {
        return Err(invalid(format!("Lagrange P2 acceptance failed: {stats:?}")));
    }
    let report = serde_json::json!({
        "schema_version": "fullmag.fem.lagrange-consistent.v1",
        "basis": "lagrange", "p2_formulation": "lagrange_consistent",
        "field_order": 2, "geometry_order": if mesh.quadratic_geometry.is_some() {2} else {1},
        "p2_map_sha256": space.map_sha256, "quadrature": "duffy_gauss_5x5x5",
        "frequency_hz": p.hz, "bias_t": req.bias_t, "drive_t": req.drive_t,
        "max_torque_apm": stats.torque_apm, "torque_tolerance_apm": req.torque_tolerance_apm,
        "initial_torque_apm": stats.initial_torque_apm, "initial_static_residual": stats.initial_static_residual,
        "static_residual": stats.static_residual, "mass_residual": stats.mass_residual,
        "mass_iterations": stats.mass_iterations, "poisson_residual": stats.poisson_residual,
        "poisson_rtol": req.poisson_rtol, "rf_residual": stats.rf_residual, "rf_rhs_norm": stats.rf_rhs_norm, "rf_rtol": req.rf_rtol,
        "active_nodes": stats.active_nodes, "free_potential": stats.free_potential, "mixed_dofs": stats.mixed_dofs,
        "steps": stats.steps, "refinements": stats.refinements, "factor_count": stats.factor_count,
        "factor_bytes": stats.factor_bytes, "peak_estimate_bytes": stats.peak_estimate_bytes,
        "workspace_budget_bytes": req.budget_bytes, "volume_m3": stats.volume_m3,
        "mean_m": stats.mean_m, "mean_dm": stats.mean_dm,
    });
    let snapshot = (p.hz == 0.0)
        .then(|| snapshot_binding(mesh, &space.coordinates, &tet, &space.edge_dofs, &tet10))
        .transpose()?;
    Ok(Solution { m, dm, stats, report, snapshot })
}

#[cfg(test)]
mod snapshot_tests {
    use super::*;

    #[test]
    fn p2_snapshot_uses_the_submitted_mfem_order_including_air() {
        let vertices = [[0, 1, 2, 3], [0, 2, 1, 4]];
        let edges = [[5, 6, 7, 8, 9, 10], [6, 5, 11, 8, 12, 13]];
        let mesh = MeshIR::from_legacy_tet4(
            "shared-face".into(),
            vec![[0., 0., 0.], [1., 0., 0.], [0., 1., 0.], [0., 0., 1.], [0., 0., -1.]],
            vertices.to_vec(), vec![1, 0],
            vec![], vec![], vec![], vec![], Default::default(),
        );
        let mut xyz = mesh.nodes.clone();
        xyz.resize(14, [0.; 3]);
        let mut cells = [
            [0, 1, 2, 3, 5, 6, 7, 8, 9, 10],
            [0, 2, 1, 4, 6, 5, 11, 8, 12, 13],
        ];
        let binding = snapshot_binding(&mesh, &xyz, &vertices, &edges, &cells).unwrap();
        assert_eq!(binding.map.local_node_count, 14);
        assert_eq!(binding.map.canonical_node_to_mfem_local_dof, (0..14).collect::<Vec<u32>>());
        cells[1].swap(4, 5);
        assert!(snapshot_binding(&mesh, &xyz, &vertices, &edges, &cells).is_err());
    }
}
