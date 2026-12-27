//! Native CPU magnetic rows for P2 and for mapped P1. The declared field
//! order determines the state layout independently of geometry and potential.
use fullmag_ir::{FemFrequencyResponsePlanIR as Plan, ResolvedFemDemagIR};

pub(super) fn rejection(plan: &Plan) -> Option<&'static str> {
    if plan.dg0_material.is_some() && (plan.mesh.quadratic_geometry.is_none()
        || plan.requested_device != fullmag_ir::ExecutionDevice::Cpu || !plan.enable_exchange
        || !matches!(plan.equilibrium, fullmag_ir::EquilibriumSourceIR::Provided))
    {
        return Some("DG0 RF requires explicit mapped CPU exchange and a provided equilibrium");
    }
    use fullmag_ir::{ExecutionDevice, ExecutionPrecision, FrequencyResponseSolverMethodIR};
    if plan.precision != ExecutionPrecision::Double || plan.requested_device == ExecutionDevice::Gpu {
        return Some("Mapped P1 and P2 RF require double-precision FEM CPU");
    }
    if plan.mesh.cells.is_empty()
        || plan.mesh.element_markers.len() != plan.mesh.cell_count()
        || plan.mesh.validate_quadratic_geometry().is_err()
    {
        return Some("Native RF requires a valid Tet4 mesh with a marker on each cell");
    }
    let vertices = plan.mesh.nodes.len();
    let expected = match (plan.fe_order, &plan.mesh.quadratic_geometry) {
        (1, Some(_)) => Some(vertices),
        (2, Some(geometry)) => vertices.checked_add(geometry.edges.len()),
        (2, None) => plan.mesh.p2_tet4_dof_count().ok(),
        _ => None,
    };
    if expected != Some(plan.equilibrium_magnetization.len()) {
        return Some("Native RF requires V coefficients for P1 or V+E for P2, including air");
    }
    if !plan.magnetostatic_bc.is_open()
        || plan.spin_wave_bc.kind() != fullmag_ir::SpinWaveBoundaryKindIR::Free
        || plan.exchange_bc != fullmag_ir::ExchangeBoundaryCondition::Neumann
        || !plan.mesh.periodic_node_pairs.is_empty()
        || !plan.mesh.periodic_boundary_pairs.is_empty()
        || !plan.periodic_constraint_sets.is_empty()
        || plan.k_sampling.as_ref().is_some_and(|k| !k.is_single_gamma())
        || !matches!(plan.demag_realization, None | Some(ResolvedFemDemagIR::PoissonRobin | ResolvedFemDemagIR::PoissonDirichlet))
    {
        return Some("Mapped P1 and P2 RF require free exchange and open nonperiodic Poisson magnetostatics");
    }
    let m = &plan.material;
    if plan.excitation.spatial_profile.is_some() || plan.include_mechanics || plan.mechanical_plan.is_some()
        || super::has_requested_dmi(plan) || m.interfacial_dmi.is_some() || m.bulk_dmi.is_some()
        || m.ms_field.is_some() || m.a_field.is_some() || m.alpha_field.is_some()
        || m.exchange_stiffness_perp.is_some() || m.a_perp_field.is_some()
        || m.dind_field.is_some() || m.dbulk_field.is_some()
        || m.uniaxial_anisotropy.is_some() || m.uniaxial_anisotropy_k2.is_some()
        || m.cubic_anisotropy_kc1.is_some() || m.cubic_anisotropy_kc2.is_some()
        || m.cubic_anisotropy_kc3.is_some() || m.ku_field.is_some() || m.ku2_field.is_some()
        || m.kc1_field.is_some() || m.kc2_field.is_some() || m.kc3_field.is_some()
    {
        return Some("Mapped P1 and P2 RF require scalar or certified DG0 exchange and Ms, uniform drive, Zeeman and optional Poisson demagnetization");
    }
    if !(cfg!(feature = "fem-gpu") || (cfg!(feature = "fem-native") && plan.is_lagrange_consistent()))
        || plan.solver_policy.as_ref().and_then(|p| p.method) == Some(FrequencyResponseSolverMethodIR::DenseReference)
    {
        return Some("Mapped P1 and P2 RF require the native CPU driven operator; dense reference is unavailable");
    }
    None
}

// A conductor can have a positive canonical marker and even share every
// vertex with magnetic cells. Select elements before compacting controls.
pub(super) fn magnetic_markers(plan: &Plan) -> Option<std::borrow::Cow<'_, [u32]>> {
    use fullmag_ir::{FemMeshPartRole, FemMeshPartSelector as Selector};
    use std::borrow::Cow;
    let markers = &plan.mesh.element_markers;
    if markers.len() != plan.mesh.cell_count() {
        return None;
    }
    if plan.mesh.quadratic_geometry.is_none() {
        return Some(Cow::Borrowed(markers));
    }
    let mut explicit = false;
    for part in &plan.mesh_parts {
        if part.role != FemMeshPartRole::MagneticObject {
            continue;
        }
        explicit = true;
        match &part.element_selector {
            Selector::ElementRange { start, count } => {
                let end = (*start as usize).checked_add(*count as usize)?;
                if *count == 0 || end > markers.len() {
                    return None;
                }
            }
            Selector::ElementMarkerSet { markers: ids } => {
                if ids.is_empty() || ids.iter().any(|id| *id == 0 || !markers.contains(id)) {
                    return None;
                }
            }
            _ => return None,
        }
    }
    let Some(mask) = super::frequency_response_magnetic_element_mask(plan) else {
        return (!explicit).then_some(Cow::Borrowed(markers.as_slice()));
    };
    if mask.len() != markers.len() || mask.iter().zip(markers).any(|(&on, &m)| on && m == 0) {
        return None;
    }
    if mask.iter().zip(markers).all(|(&on, &m)| on == (m != 0)) {
        return Some(Cow::Borrowed(markers));
    }
    Some(Cow::Owned(mask.iter().zip(markers)
        .map(|(&on, &m)| if on { m } else { 0 })
        .collect()))
}

pub(super) fn validated_space(plan: &Plan) -> Option<crate::native_fem::P2MagnetizationSpace> {
    let markers = magnetic_markers(plan)?;
    let mut space = crate::native_fem::p2_magnetization_space(&plan.mesh).ok()?;
    if let std::borrow::Cow::Owned(selected) = markers {
        space.active.fill(false);
        let cells = plan.mesh.require_tet4_elements().ok()?;
        for ((cell, edges), marker) in cells.iter().zip(&space.edge_dofs).zip(selected) {
            if marker == 0 {
                continue;
            }
            for &id in cell.iter().chain(edges) {
                *space.active.get_mut(id as usize)? = true;
            }
        }
    }
    space.validate_state(&plan.equilibrium_magnetization).ok()?;
    Some(space)
}

pub(super) fn active(plan: &Plan) -> Option<Vec<usize>> {
    active_in_space(plan, &validated_space(plan)?)
}

pub(super) fn active_in_space(
    plan: &Plan,
    space: &crate::native_fem::P2MagnetizationSpace,
) -> Option<Vec<usize>> {
    let ids: Vec<_> = space.active.iter().enumerate()
        .filter_map(|(i, &enabled)| enabled.then_some(i)).collect();
    if ids.is_empty() || !plan.magnetic_response_nodes().eq(ids.iter().copied()) {
        return None;
    }
    Some(ids)
}

// Only the two endpoints of one edge are sorted. Ordering the table by
// vertex pairs would detach the exchange rows and m0 from their MFEM DOFs.
#[cfg(any(feature = "fem-gpu", test))]
pub(super) fn compact_bernstein_edges(
    space: &crate::native_fem::P2MagnetizationSpace,
    ids: &[usize],
    compact: &[Option<u64>],
) -> Option<Vec<[u32; 2]>> {
    let nv = ids.partition_point(|&id| id < space.vertex_count);
    if nv < 4 || ids.len() - nv < 6 {
        return None;
    }
    let endpoint = |global: u32| {
        let local = compact.get(global as usize).copied().flatten()?;
        u32::try_from(local).ok().filter(|&v| (v as usize) < nv)
    };
    ids[nv..].iter().map(|&id| {
        let &[a, b] = space.edge_vertices.get(id.checked_sub(space.vertex_count)?)?;
        let pair = [endpoint(a)?, endpoint(b)?];
        (pair[0] < pair[1]).then_some(pair)
    }).collect()
}

#[cfg(feature = "fem-gpu")]
pub(super) mod native {
    use super::Plan;
    use crate::frequency_response::{
        NativeDrivenFrequencyResponseExchangeEdge as Edge, open_p1::Rows,
    };
    use crate::native_fem::PackedNativeMesh;
    use std::ffi::c_void;

    struct Output {
        count: usize,
        // v2 has a uniform Ms. v3 must deliver a separate moment array.
        ms: Option<f64>,
        moments: Vec<f64>,
        scales: Vec<f64>,
        volumes: Vec<f64>,
        edges: Vec<Edge>,
    }

    impl Output {
        fn from_csr(
            &mut self,
            volume: &[f64],
            moments: Option<&[f64]>,
            offsets: &[i32],
            columns: &[i32],
            entries: &[f64],
        ) -> Option<()> {
            let n = self.count;
            if offsets[0] != 0 || offsets[n] as usize != entries.len() || !self.scales.is_empty() {
                return None;
            }
            self.edges.try_reserve(entries.len()/2).ok()?;
            for i in 0..n {
                let w = volume[i];
                let mu0 = 4.0e-7 * std::f64::consts::PI;
                let scale = match (self.ms, moments) {
                    (Some(ms), None) => 2. / (mu0 * ms * w),
                    (None, Some(m)) if m[i].is_finite() && m[i] > 0. => 2. / (mu0 * m[i]),
                    _ => return None,
                };
                if !w.is_finite() || w <= 0. || !scale.is_finite() || scale <= 0. {
                    return None;
                }
                self.scales.push(scale);
                let range = offsets[i] as usize..offsets[i+1] as usize;
                if range.is_empty() || range.end > entries.len() {
                    return None;
                }
                for k in range {
                    let j = columns[k] as usize;
                    let stiffness = entries[k];
                    if j >= n || !stiffness.is_finite() {
                        return None;
                    }
                    if i < j && stiffness != 0. {
                        self.edges.push(Edge { node_i: i as u64, node_j: j as u64, stiffness });
                    }
                }
            }
            self.volumes.try_reserve_exact(n).ok()?;
            self.volumes.extend_from_slice(volume);
            if let Some(m) = moments {
                self.moments.try_reserve_exact(n).ok()?;
                self.moments.extend_from_slice(m);
            }
            Some(())
        }
    }

    // SAFETY: MFEM invokes the callback once, synchronously, with immutable
    // arrays owned by its live CSR and linear form. No slices escape the call.
    unsafe extern "C" fn receive(
        data: *mut c_void, n: u64, volumes: *const f64, offsets: *const i32,
        columns: *const i32, entries: *const f64, nnz: u64,
    ) -> i32 {
        // SAFETY: v2 provides no moment array and sets an explicit uniform Ms.
        unsafe { receive_rows(data, n, volumes, std::ptr::null(), offsets, columns, entries, nnz) }
    }

    unsafe extern "C" fn receive_rows(
        data: *mut c_void,
        n: u64,
        volumes: *const f64,
        moments: *const f64,
        offsets: *const i32,
        columns: *const i32,
        entries: *const f64,
        nnz: u64,
    ) -> i32 {
        // Limit the byte size too, including the n+1 offsets on 32-bit hosts.
        let max_doubles = (isize::MAX as usize / std::mem::size_of::<f64>()) as u64;
        if data.is_null() || volumes.is_null() || offsets.is_null()
            || n > max_doubles || nnz > max_doubles
            || columns.is_null() || entries.is_null() || n == 0 || nnz == 0
            || n > i32::MAX as u64 || nnz > i32::MAX as u64
        {
            return -1;
        }
        let output = unsafe { &mut *data.cast::<Output>() };
        if n != output.count as u64 || output.ms.is_some() != moments.is_null() {
            return -1;
        }
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
            output.from_csr(
                std::slice::from_raw_parts(volumes, n as usize),
                if moments.is_null() {
                    None
                } else {
                    Some(std::slice::from_raw_parts(moments, n as usize))
                },
                std::slice::from_raw_parts(offsets, n as usize + 1),
                std::slice::from_raw_parts(columns, nnz as usize),
                std::slice::from_raw_parts(entries, nnz as usize),
            )
        }));
        if matches!(outcome, Ok(Some(()))) { 0 } else { -1 }
    }

    pub(in crate::frequency_response) struct Dg0Rows {
        pub(in crate::frequency_response) edges: Vec<Edge>,
        pub(in crate::frequency_response) rows: Rows,
        pub(in crate::frequency_response) volumes_m3: Vec<f64>,
        pub(in crate::frequency_response) moments_am2: Vec<f64>,
    }

    /// The caller supplies both DG0 arrays and the identity of their packed
    /// mesh. The scalar template cannot represent a jump at an interface.
    pub(in crate::frequency_response) fn assemble_dg0(
        plan: &Plan,
        magnetic: &[usize],
        source_topology_v3: &str,
        exchange_j_per_m: &[f64],
        ms_a_per_m: &[f64],
    ) -> Result<Dg0Rows, String> {
        if let Some(reason) = super::rejection(plan) {
            return Err(reason.into());
        }
        let mesh = &plan.mesh;
        let count = mesh.cell_count();
        if mesh.quadratic_geometry.is_none()
            || exchange_j_per_m.len() != count
            || ms_a_per_m.len() != count
        {
            return Err("DG0 RF requires a mapped Tet4 mesh and both complete cell arrays".into());
        }
        fullmag_ir::validate_mesh_for_execution(mesh).map_err(|why| why.join(", "))?;
        if mesh.mixed_topology_fingerprint_v3()? != source_topology_v3 {
            return Err("DG0 RF source topology or cell order has changed".into());
        }
        if magnetic.is_empty()
            || !plan.magnetic_response_nodes().eq(magnetic.iter().copied())
            || plan.equilibrium_magnetization.len() > i32::MAX as usize
        {
            return Err("Inconsistent DG0 RF magnetic control map".into());
        }
        // The legacy magnetic mask permits truncated segment ranges. Refuse
        // them before resolving a cell-indexed field on the shared substrate.
        if plan.object_segments.iter().any(|segment| {
            (segment.element_start as usize)
                .checked_add(segment.element_count as usize)
                .is_none_or(|end| end > count)
        }) || (!plan.mesh_parts.is_empty() && !plan.mesh_parts.iter().any(|part| {
            part.role == fullmag_ir::FemMeshPartRole::MagneticObject
        })) {
            return Err("Missing or out-of-range DG0 RF material selection".into());
        }
        let markers = super::magnetic_markers(plan).ok_or("Invalid DG0 RF cell selection")?;
        for (i, &marker) in markers.iter().enumerate() {
            let a = exchange_j_per_m[i];
            let ms = ms_a_per_m[i];
            if !a.is_finite() || a < 0. || !ms.is_finite()
                || (!plan.enable_exchange && a != 0.)
                || (marker == 0 && (a != 0. || ms != 0.))
                || (marker != 0 && ms <= 0.)
            {
                return Err(format!("Invalid DG0 RF coefficients at cell {i}"));
            }
        }
        let mut packed = PackedNativeMesh::new(mesh);
        packed.normalize_v3_one_owner_material_interfaces(mesh);
        if let std::borrow::Cow::Owned(selected) = markers {
            packed.replace_cell_markers(&selected);
        }
        let desc = packed.descriptor(mesh);
        let compact: Vec<u64> = magnetic.iter().map(|&id| id as u64).collect();
        let mut out = Output {
            count: magnetic.len(),
            ms: None,
            moments: Vec::new(),
            scales: Vec::with_capacity(magnetic.len()),
            edges: Vec::new(),
            volumes: Vec::new(),
        };
        let mut error = [0 as std::ffi::c_char; 512];
        // SAFETY: mesh, packed buffers, DG0 slices, compact indices and out
        // live through the synchronous callback. Nothing is retained by C++.
        let status = unsafe {
            fullmag_fem_sys::fullmag_fem_bernstein_rf_rows_v3(
                &desc, plan.fe_order,
                exchange_j_per_m.as_ptr(), exchange_j_per_m.len() as u64,
                ms_a_per_m.as_ptr(), ms_a_per_m.len() as u64,
                compact.as_ptr(), compact.len() as u64,
                plan.equilibrium_magnetization.len() as u64,
                receive_rows, std::ptr::from_mut(&mut out).cast(),
                error.as_mut_ptr(), error.len(),
            )
        };
        if status != 0 {
            // SAFETY: the initialized error buffer is NUL terminated by snprintf.
            let detail = unsafe { std::ffi::CStr::from_ptr(error.as_ptr()) };
            return Err(format!("DG0 RF assembly failed: {}", detail.to_string_lossy()));
        }
        if out.scales.len() != magnetic.len() || out.volumes.len() != magnetic.len()
            || out.moments.len() != magnetic.len()
            || (out.edges.is_empty() && exchange_j_per_m.iter().any(|&a| a > 0.))
        {
            return Err("Incomplete native DG0 RF output".into());
        }
        Ok(Dg0Rows {
            edges: out.edges,
            rows: Rows { exchange_row_scale: out.scales },
            volumes_m3: out.volumes,
            moments_am2: out.moments,
        })
    }

    pub(in crate::frequency_response) fn assemble(
        plan: &Plan,
        magnetic: &[usize],
    ) -> Option<(Vec<Edge>, Rows, Vec<f64>)> {
        if plan.dg0_material.is_some() || super::rejection(plan).is_some() {
            return None;
        }
        let mut packed = PackedNativeMesh::new(&plan.mesh);
        packed.normalize_v3_one_owner_material_interfaces(&plan.mesh);
        if let std::borrow::Cow::Owned(selected) = super::magnetic_markers(plan)? {
            packed.replace_cell_markers(&selected);
        }
        let desc = packed.descriptor(&plan.mesh);
        let compact: Vec<u64> = magnetic.iter().map(|&i| i as u64).collect();
        let a = if plan.enable_exchange { plan.material.exchange_stiffness } else { 0. };
        let mut out = Output {
            count: compact.len(), ms: Some(plan.material.saturation_magnetisation),
            moments: Vec::new(),
            scales: Vec::with_capacity(compact.len()), edges: Vec::new(),
            volumes: Vec::new(),
        };
        let mut error = [0 as std::ffi::c_char; 512];
        // All borrows live past the synchronous callback. The native
        // assembler never stores the output pointer or compact map.
        let rc = unsafe {
            fullmag_fem_sys::fullmag_fem_bernstein_rf_rows_v2(
                &desc, plan.fe_order, a, compact.as_ptr(), compact.len() as u64,
                plan.equilibrium_magnetization.len() as u64, receive,
                std::ptr::from_mut(&mut out).cast(), error.as_mut_ptr(), error.len(),
            )
        };
        if rc != 0 {
            let reason = unsafe { std::ffi::CStr::from_ptr(error.as_ptr()) };
            eprintln!("P{} RF assembly failed: {}", plan.fe_order, reason.to_string_lossy());
            return None;
        }
        if out.scales.len() != magnetic.len() || (a > 0. && out.edges.is_empty()) {
            return None;
        }
        Some((out.edges, Rows { exchange_row_scale: out.scales }, out.volumes))
    }
}

#[cfg(feature = "fem-gpu")]
pub(super) use native::assemble;
