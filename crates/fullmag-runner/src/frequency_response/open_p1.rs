//! Magnetic P1 rows for open-boundary CPU response. Edge coefficients are
//! signed off-diagonal entries of the weak exchange stiffness (joules).
use super::{
    NativeDrivenFrequencyResponseExchangeEdge as Edge, NativeProductionCpuPayload, RunError,
    dot3, has_requested_dmi, normalize3, tetra_p1_geometry,
};
use fullmag_ir::{FemFrequencyResponsePlanIR, SpinWaveBoundaryKindIR};
use std::collections::BTreeMap;

pub(super) struct Rows {
    pub(super) exchange_row_scale: Vec<f64>,
}

pub(super) fn applies(plan: &FemFrequencyResponsePlanIR) -> bool {
    plan.magnetostatic_bc.is_open()
        && plan.spin_wave_bc.kind() == SpinWaveBoundaryKindIR::Free
        && plan.mesh.periodic_node_pairs.is_empty()
        && plan.periodic_constraint_sets.is_empty()
        && !has_requested_dmi(plan)
}

pub(super) fn assemble(
    plan: &FemFrequencyResponsePlanIR,
    compact: &[Option<u64>],
    magnetic: &[usize],
) -> Option<(Vec<Edge>, Rows, Vec<f64>)> {
    if plan.fe_order != 1 {
        return None;
    }
    if plan.mesh.quadratic_geometry.is_some() {
        if compact.len() != plan.mesh.nodes.len()
            || magnetic.iter().enumerate().any(|(i, &v)| {
                compact.get(v).copied().flatten() != Some(i as u64)
            })
        {
            return None;
        }
        // A P1 field on a quadratic map has nonconstant physical gradients.
        return super::open_p2::assemble(plan, magnetic);
    }
    if !plan.enable_exchange && plan.mesh.cells.is_empty() {
        let rows = Rows { exchange_row_scale: vec![1.; magnetic.len()] };
        return Some((Vec::new(), rows, Vec::new()));
    }
    let elements = plan.mesh.require_tet4_elements().ok()?;
    let markers = &plan.mesh.element_markers;
    let material = &plan.material;
    if (!markers.is_empty() && markers.len() != elements.len())
        || (plan.enable_exchange && (material.a_field.as_ref().is_some_and(|a| a.len() != compact.len())
            || material.exchange_stiffness_perp.is_some() || material.a_perp_field.is_some()
            || plan.exchange_bc != fullmag_ir::ExchangeBoundaryCondition::Neumann))
    {
        return None;
    }
    let mut volume = vec![0.; magnetic.len()];
    let mut stiffness = BTreeMap::<(u64, u64), f64>::new();
    for (t, &tet) in elements.iter().enumerate() {
        if markers.get(t) == Some(&0) {
            continue;
        }
        let geometry = tetra_p1_geometry(&plan.mesh.nodes, tet)?;
        let mut ids = [0; 4];
        let mut a = 0.;
        for (local, &full) in tet.iter().enumerate() {
            let full = full as usize;
            ids[local] = (*compact.get(full)?)?;
            volume[ids[local] as usize] += geometry.volume * 0.25;
            if !plan.enable_exchange {
                continue;
            }
            let value = material.a_field.as_ref()
                .map_or(material.exchange_stiffness, |field| field[full]);
            if !value.is_finite() || value < 0. {
                return None;
            }
            // P1 A times two constant gradients integrates exactly at the centroid.
            a += value * 0.25;
        }
        if !plan.enable_exchange {
            continue;
        }
        let g = geometry.grad_shape;
        for i in 0..4 {
            for j in i + 1..4 {
                let key = (ids[i].min(ids[j]), ids[i].max(ids[j]));
                let dot: f64 = (0..3).map(|k| g[3*i+k] * g[3*j+k]).sum();
                *stiffness.entry(key).or_default() += a * geometry.volume * dot;
            }
        }
    }
    let mut exchange_row_scale = Vec::with_capacity(magnetic.len());
    for (&full, &volume) in magnetic.iter().zip(&volume) {
        let ms = material.ms_field.as_ref()
            .map_or(material.saturation_magnetisation, |field| field[full]);
        let scale = 2. / (4.0e-7 * std::f64::consts::PI * ms * volume);
        if !scale.is_finite() || scale <= 0. {
            return None;
        }
        exchange_row_scale.push(scale);
    }
    if (plan.enable_exchange && stiffness.is_empty()) || stiffness.values().any(|k| !k.is_finite()) {
        return None;
    }
    let edges = stiffness.into_iter().map(|((node_i, node_j), stiffness)| {
        Edge { node_i, node_j, stiffness }
    }).collect();
    Some((edges, Rows { exchange_row_scale }, volume))
}

impl NativeProductionCpuPayload {
    /// Compare the signed RF exchange rows with the freshly assembled
    /// effective-field contribution on the full PG-BB control order.
    pub(super) fn mapped_exchange_discrepancy(
        &self,
        mut difference: Vec<[f64; 3]>,
    ) -> Result<f64, RunError> {
        let invalid = || RunError {
            message: "Invalid mapped exchange control, field or scale".into(),
        };
        let rows = self.p1_cpu_rows.as_ref().ok_or_else(invalid)?;
        let m = &self.equilibrium_magnetization;
        let active = &self.magnetic_node_indices;
        if active.is_empty() || active.len() != m.len()
            || rows.exchange_row_scale.len() != active.len()
            || active.iter().any(|&i| i >= difference.len())
        {
            return Err(invalid());
        }
        for edge in &self.exchange_edges {
            let (i, j) = (edge.node_i as usize, edge.node_j as usize);
            if i >= m.len() || j >= m.len() || i == j { return Err(invalid()); }
            for k in 0..3 {
                let term = edge.stiffness * (m[i][k] - m[j][k]);
                difference[active[i]][k] -= rows.exchange_row_scale[i] * term;
                difference[active[j]][k] += rows.exchange_row_scale[j] * term;
            }
        }
        let mut maximum = 0.0_f64;
        for (&i, &v) in active.iter().zip(m) {
            let delta = difference[i];
            let error = dot3(v, v).sqrt() * dot3(delta, delta).sqrt();
            if !error.is_finite() { return Err(invalid()); }
            maximum = maximum.max(error);
        }
        Ok(maximum)
    }

    /// Longitudinal part of the static internal field. Zeeman is already
    /// applied in the native operator. The open CPU ABI defines this row with
    /// m0 . H_ani0 included, and its adapter keeps that term from being counted
    /// twice. Never use a display field for H_d.
    pub(super) fn internal_longitudinal_field(
        &self,
        demag: Option<&[[f64; 3]]>,
    ) -> Result<Vec<f64>, RunError> {
        let invalid = || RunError {
            message: "FEM CPU response requires finite static internal fields on every magnetic node".into(),
        };
        let rows = self.p1_cpu_rows.as_ref().ok_or_else(invalid)?;
        let m = self.equilibrium_magnetization.iter().copied()
            .map(normalize3).collect::<Option<Vec<_>>>().ok_or_else(invalid)?;
        let mut field = vec![0.; m.len()];
        for (i, &full) in self.magnetic_node_indices.iter().enumerate() {
            if let Some(h) = demag {
                field[i] += dot3(m[i], *h.get(full).ok_or_else(invalid)?);
            }
            if let Some(axis) = self.uniaxial_anisotropy_axis {
                field[i] += self.uniaxial_anisotropy_field_a_per_m * dot3(m[i], axis).powi(2);
            }
        }
        for edge in &self.exchange_edges {
            let (i, j) = (edge.node_i as usize, edge.node_j as usize);
            // Half the squared chord avoids cancellation for nearly parallel spins.
            let diff = [m[i][0] - m[j][0], m[i][1] - m[j][1], m[i][2] - m[j][2]];
            let term = 0.5 * edge.stiffness * dot3(diff, diff);
            field[i] += rows.exchange_row_scale[i] * term;
            field[j] += rows.exchange_row_scale[j] * term;
        }
        if field.iter().any(|v| !v.is_finite()) {
            return Err(invalid());
        }
        Ok(field)
    }
}
