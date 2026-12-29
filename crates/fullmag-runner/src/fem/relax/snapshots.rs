//! Field snapshot helpers for native FEM relaxation outputs.

use fullmag_ir::FemPlanIR;

use crate::antenna_fields::compute_antenna_field_at_time;
use crate::native_fem::NativeFemBackend;
use crate::quantities::normalized_quantity_name;
use crate::types::{FieldSnapshot, RunError};

use crate::artifact_pipeline::{ArtifactEnqueueMetrics, ArtifactRecorder, FieldSampleTargets};
use crate::dispatch::FemEngine;
use crate::types::StepStats;

/// Time schedules and accepted-step autosave can be due independently for the same field.
pub(crate) fn field_sample_targets<'a>(
    regular: impl IntoIterator<Item = &'a str>,
    accepted: Vec<String>,
    separate: bool,
) -> std::collections::BTreeMap<String, FieldSampleTargets> {
    use FieldSampleTargets::{RegularAndStage, RegularOnly, StageOnly};
    let mut fields = std::collections::BTreeMap::new();
    for name in regular {
        fields.insert(
            name.to_owned(),
            if separate {
                RegularOnly
            } else {
                RegularAndStage
            },
        );
    }
    for name in accepted {
        fields
            .entry(name)
            .and_modify(|targets| *targets = RegularAndStage)
            .or_insert(if separate { StageOnly } else { RegularAndStage });
    }
    fields
}

// Save the full nodal density before any display resampling. The native
// snapshots are captured at the same accepted state as the scalar table.
pub(crate) fn energy_snapshot(
    backend: &NativeFemBackend,
    node_count: usize,
    name: &str,
    stats: &StepStats,
) -> Result<Option<FieldSnapshot>, RunError> {
    if !matches!(name, "eden_ex" | "eden_total") {
        return Ok(None);
    }
    let request = crate::types::LivePreviewRequest {
        quantity: name.to_owned(),
        ..Default::default()
    };
    let snapshot = backend
        .begin_energy_density_snapshot(&request, node_count, stats.step, stats.time, stats.dt)?
        .ok_or_else(|| RunError {
            message: format!("FEM energy density '{name}' is not available"),
        })?;
    Ok(Some(FieldSnapshot::spatial_scalar(
        name,
        stats.step,
        stats.time,
        stats.dt,
        snapshot.into_density_values()?,
    )))
}

pub(crate) fn record_field_sample(
    backend: &NativeFemBackend,
    engine: FemEngine,
    plan: &FemPlanIR,
    artifacts: &mut ArtifactRecorder,
    node_count: usize,
    name: String,
    stats: &StepStats,
    targets: FieldSampleTargets,
) -> Result<ArtifactEnqueueMetrics, RunError> {
    let snapshot = if let Some(density) = energy_snapshot(backend, node_count, &name, stats)? {
        density
    } else if engine == FemEngine::CpuNative && is_antenna_field_snapshot(&name) {
        build_antenna_field_snapshot(plan, &name, stats.step, stats.time, stats.dt)?
    } else if backend.has_cpu_mechanics() && is_mechanics_field_snapshot(&name) {
        build_mechanics_field_snapshot(backend, &name, stats.step, stats.time, stats.dt)?
    } else if artifacts.is_streaming() {
        let native = backend.begin_field_snapshot(&name, stats.step, stats.time, stats.dt)?;
        return artifacts.record_native_fem_field_sample(native, targets);
    } else {
        let values = copy_native_fem_field_snapshot(backend, &name, node_count)?;
        FieldSnapshot {
            name,
            step: stats.step,
            time: stats.time,
            solver_dt: stats.dt,
            component_count: 3,
            component_order: "xyz".into(),
            location: "sample".into(),
            scope: "full".into(),
            revision: stats.step.saturating_add(1),
            values: FieldSnapshot::flatten_vec3(values),
        }
    };
    artifacts.record_field_sample(snapshot, targets)
}

fn antenna_snapshot_component(name: &str) -> Option<Option<usize>> {
    let (base, component) = name.split_once('.').unwrap_or((name, "3D"));
    if normalized_quantity_name(base).ok() != Some("H_ant") {
        return None;
    }
    Some(match component {
        "3D" => None,
        "x" => Some(0),
        "y" => Some(1),
        "z" => Some(2),
        _ => return None,
    })
}

pub(crate) fn is_antenna_field_snapshot(name: &str) -> bool {
    antenna_snapshot_component(name).is_some()
}

pub(crate) fn is_mechanics_field_snapshot(name: &str) -> bool {
    matches!(
        name,
        "u" | "u_dot"
            | "eps"
            | "sigma"
            | "eden_el"
            | "eden_mel"
            | "eden_kin_el"
            | "omega_rot"
            | "sigma_rot"
            | "pressure"
            | "omega_lat_dot"
            | "sigma_edh"
            | "gl_strain"
            | "pk2_stress"
            | "pk1_stress"
            | "phi_e"
            | "e_field"
            | "d_field"
    )
}

pub(crate) fn build_mechanics_field_snapshot(
    backend: &NativeFemBackend,
    name: &str,
    step: u64,
    time: f64,
    solver_dt: f64,
) -> Result<FieldSnapshot, RunError> {
    backend.copy_mechanics_field_snapshot(name, step, time, solver_dt)
}

pub(crate) fn build_antenna_field_snapshot(
    plan: &FemPlanIR,
    name: &str,
    step: u64,
    time: f64,
    solver_dt: f64,
) -> Result<FieldSnapshot, RunError> {
    let component = antenna_snapshot_component(name).ok_or_else(|| RunError {
        message: format!("unsupported direct FEM antenna field snapshot '{name}'"),
    })?;
    let values = compute_antenna_field_at_time(plan, time)?;
    if values.len() != plan.mesh.nodes.len() {
        return Err(RunError {
            message: format!(
                "direct FEM antenna field snapshot '{}' returned {} nodes, expected {}",
                name,
                values.len(),
                plan.mesh.nodes.len()
            ),
        });
    }
    let values = match component {
        Some(index) => values
            .into_iter()
            .map(|value| [value[index], 0.0, 0.0])
            .collect(),
        None => values,
    };
    Ok(FieldSnapshot {
        name: name.to_string(),
        step,
        time,
        solver_dt,
        component_count: 3,
        component_order: "xyz".into(),
        location: "sample".into(),
        scope: "full".into(),
        revision: step.saturating_add(1),
        values: FieldSnapshot::flatten_vec3(values),
    })
}

pub(crate) fn copy_native_fem_field_snapshot(
    backend: &NativeFemBackend,
    name: &str,
    node_count: usize,
) -> Result<Vec<[f64; 3]>, RunError> {
    let quantity = normalized_quantity_name(name).map_err(|_| RunError {
        message: format!("unsupported native FEM field snapshot '{}'", name),
    })?;
    let values = backend
        .begin_field_snapshot(quantity, 0, 0.0, 0.0)?
        .into_vector_field()?;
    if values.len() != node_count {
        return Err(RunError {
            message: format!(
                "native FEM field snapshot '{}' returned {} nodes, expected {}",
                quantity,
                values.len(),
                node_count
            ),
        });
    }
    Ok(values)
}

#[cfg(test)]
mod tests {
    use super::is_mechanics_field_snapshot;

    #[test]
    fn finite_strain_stress_fields_route_through_mechanics_snapshot_copy() {
        for name in ["gl_strain", "pk1_stress", "pk2_stress"] {
            assert!(is_mechanics_field_snapshot(name), "{name}");
        }
        assert!(!is_mechanics_field_snapshot("m"));
    }
}
