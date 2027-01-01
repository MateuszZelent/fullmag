//! Runtime table-autosave support for scalar chart rows.

use std::fs;
use std::io::{self, Write};
use std::path::Path;

use crate::schedules::FieldScheduleClock;
use crate::types::StepStats;

pub const DEFAULT_TABLE_ID: &str = "default";
pub const DEFAULT_TABLE_COLUMNS: &[&str] =
    &["step", "t", "mx", "my", "mz", "e_total", "max_torque"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableColumnMeta {
    pub column_id: String,
    pub quantity_id: String,
    pub label: String,
    pub unit: String,
    pub dimension: String,
    pub component: Option<String>,
    pub reduction: Option<String>,
    pub value_type: String,
    pub scope: String,
    pub object_id: Option<String>,
    pub expression_id: Option<String>,
    pub weighting: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TableRow {
    pub cursor: u64,
    pub values: Vec<f64>,
    pub sample_policy: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TableWindow {
    pub revision: u64,
    pub schema_revision: u64,
    pub cursor_start: u64,
    pub cursor_end: u64,
    pub total_rows: u64,
    pub returned_rows: u64,
    pub columns: Vec<TableColumnMeta>,
    pub rows: Vec<TableRow>,
    pub resync_required: bool,
}

#[derive(Debug, Clone)]
pub struct TableAutosaveConfig {
    pub table_id: String,
    pub cadence: TableAutosaveCadence,
    pub columns: Vec<TableColumnMeta>,
    pub sampling_resolution: Option<serde_json::Value>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum TableAutosaveCadence {
    SimulationTime { sample_period_s: f64 },
    AcceptedSteps { every_steps: u64 },
}

impl TableAutosaveConfig {
    pub fn from_ir(ir: &fullmag_ir::TableAutosaveIR) -> Result<Self, String> {
        if ir.table_id.trim().is_empty() {
            return Err("table_autosave.table_id must not be empty".to_string());
        }
        let cadence = if let Some(every_steps) = ir.accepted_step_cadence() {
            if every_steps == 0 {
                return Err("table_autosave.every_steps must be positive".to_string());
            }
            TableAutosaveCadence::AcceptedSteps { every_steps }
        } else {
            let sample_period_s = ir
                .explicit_sample_period_s()
                .or(ir.resolved_sample_period_s)
                .ok_or_else(|| {
                    if ir.requests_auto_sinc_cutoff() {
                        "table_autosave has unresolved automatic sampling; the planner must resolve it before runtime dispatch".to_string()
                    } else {
                        "table_autosave sampling period is unresolved".to_string()
                    }
                })?;
            if !sample_period_s.is_finite() || sample_period_s <= 0.0 {
                return Err("table_autosave.sample_period_s must be positive".to_string());
            }
            TableAutosaveCadence::SimulationTime { sample_period_s }
        };
        let quantity_ids: Vec<&str> = if ir.quantities.is_empty() {
            DEFAULT_TABLE_COLUMNS.to_vec()
        } else {
            ir.quantities.iter().map(String::as_str).collect()
        };
        let mut columns = Vec::with_capacity(quantity_ids.len() + ir.expressions.len() * 3);
        for quantity_id in quantity_ids {
            if quantity_id == "vortex_core_state" {
                for sub_id in [
                    "vortex_core_x_m",
                    "vortex_core_y_m",
                    "vortex_core_polarity",
                    "vortex_core_chirality",
                    "vortex_core_radius_m",
                ] {
                    columns.push(
                        table_column_meta(sub_id).ok_or_else(|| {
                            format!("unsupported table_autosave quantity '{sub_id}'")
                        })?,
                    );
                }
            } else {
                columns.push(
                    table_column_meta(quantity_id).ok_or_else(|| {
                        format!("unsupported table_autosave quantity '{quantity_id}'")
                    })?,
                );
            }
        }
        for expression in &ir.expressions {
            columns.extend(table_expression_columns(expression)?);
        }
        Ok(Self {
            table_id: ir.table_id.clone(),
            cadence,
            columns,
            sampling_resolution: None,
        })
    }

    pub fn with_sampling_resolution(
        mut self,
        sampling_resolution: Option<serde_json::Value>,
    ) -> Self {
        self.sampling_resolution = sampling_resolution;
        self
    }
}

#[derive(Debug, Clone)]
pub struct TableStore {
    config: TableAutosaveConfig,
    rows: Vec<TableRow>,
    last_sampled_step: Option<u64>,
    last_physical_time: Option<f64>,
    segment_offset: f64,
    next_sample_t: Option<f64>,
    schema_revision: u64,
}

impl TableStore {
    pub fn new(config: TableAutosaveConfig) -> Self {
        Self {
            config,
            rows: Vec::new(),
            last_sampled_step: None,
            last_physical_time: None,
            segment_offset: 0.0,
            next_sample_t: Some(0.0),
            schema_revision: 1,
        }
    }

    pub fn table_id(&self) -> &str {
        &self.config.table_id
    }

    pub fn revision(&self) -> u64 {
        self.rows.len() as u64
    }

    pub fn last_row(&self) -> Option<&TableRow> {
        self.rows.last()
    }

    pub fn cadence(&self) -> &TableAutosaveCadence {
        &self.config.cadence
    }

    pub fn column_ids(&self) -> Vec<String> {
        self.config
            .columns
            .iter()
            .map(|column| column.column_id.clone())
            .collect()
    }

    pub fn append_if_due(&mut self, stats: &StepStats) -> Result<bool, String> {
        self.append_if_due_on_clock(stats, FieldScheduleClock::Solver)
    }

    pub(crate) fn append_if_due_on_clock(
        &mut self,
        stats: &StepStats,
        clock: FieldScheduleClock,
    ) -> Result<bool, String> {
        let sample_policy = match &self.config.cadence {
            TableAutosaveCadence::SimulationTime { sample_period_s } => {
                let sample_period_s = *sample_period_s;
                let next_sample_t = match clock {
                    FieldScheduleClock::Mechanics(origin) if self.rows.is_empty() => origin,
                    FieldScheduleClock::Fem { origin, offset, .. } if self.rows.is_empty() => {
                        clock.first_deadline(origin - offset, sample_period_s)
                    }
                    _ => self.next_sample_t.expect("time cadence owns next sample time"),
                };
                let through = clock.due_through(stats.time, sample_period_s);
                if through < next_sample_t {
                    return Ok(false);
                }
                let policy = if stats.time > clock.due_through(next_sample_t, sample_period_s) {
                    Some("coalesced_to_step".to_string())
                } else {
                    None
                };
                self.next_sample_t = Some(clock.next_deadline(next_sample_t, sample_period_s, through));
                policy
            }
            TableAutosaveCadence::AcceptedSteps { every_steps } => {
                let every_steps = *every_steps;
                if self.last_sampled_step == Some(stats.step)
                    || (stats.step != 0 && stats.step % every_steps != 0)
                {
                    return Ok(false);
                }
                Some("accepted_step_cadence".to_string())
            }
        };
        self.segment_offset = match clock {
            FieldScheduleClock::Fem { offset, .. } => offset,
            _ => 0.0,
        };
        self.append(stats, sample_policy)
    }

    /// Include the last accepted state even if it falls between samples.
    pub fn append_final_if_needed(&mut self, stats: &StepStats) -> Result<bool, String> {
        if self.last_sampled_step == Some(stats.step)
            || self.last_physical_time.is_some_and(|time| {
                // Subtracting the segment origin changes the size of one ULP.
                crate::time_events::same_physical_time(time, self.segment_offset + stats.time)
            })
        {
            return Ok(false);
        }
        self.append(stats, Some("final_accepted_state".to_string()))
    }

    fn append(&mut self, stats: &StepStats, sample_policy: Option<String>) -> Result<bool, String> {
        let values = self
            .config
            .columns
            .iter()
            .map(|column| table_column_value_for_meta(stats, column))
            .collect::<Result<Vec<_>, _>>()?;
        let cursor = self.rows.len() as u64 + 1;
        self.rows.push(TableRow {
            cursor,
            values,
            sample_policy,
        });
        self.last_sampled_step = Some(stats.step);
        if matches!(self.config.cadence, TableAutosaveCadence::SimulationTime { .. }) {
            self.last_physical_time = Some(self.segment_offset + stats.time);
        }
        Ok(true)
    }

    pub fn window_after(&self, cursor: Option<u64>, limit: Option<u64>) -> TableWindow {
        let revision = self.revision();
        let resync_required = cursor.is_some_and(|cursor| cursor > revision);
        let start = if resync_required {
            self.rows.len()
        } else {
            cursor.unwrap_or(0).min(revision) as usize
        };
        let limit = limit.unwrap_or(5_000).max(1) as usize;
        let rows = self
            .rows
            .iter()
            .skip(start)
            .take(limit)
            .cloned()
            .collect::<Vec<_>>();
        let cursor_start = rows
            .first()
            .map(|row| row.cursor)
            .unwrap_or(cursor.unwrap_or(revision));
        let cursor_end = rows
            .last()
            .map(|row| row.cursor)
            .unwrap_or(cursor.unwrap_or(revision));
        TableWindow {
            revision,
            schema_revision: self.schema_revision,
            cursor_start,
            cursor_end,
            total_rows: revision,
            returned_rows: rows.len() as u64,
            columns: self.config.columns.clone(),
            rows,
            resync_required,
        }
    }

    pub fn write_artifacts(&self, artifact_dir: &Path) -> io::Result<()> {
        let table_dir = artifact_dir.join("tables").join(&self.config.table_id);
        fs::create_dir_all(&table_dir)?;
        write_table_csv(
            &table_dir.join("table.csv"),
            &self.config.columns,
            &self.rows,
        )?;
        write_table_json(&table_dir.join("table.json"), &self.rows)?;
        write_schema_json(&table_dir.join("schema.json"), &self.config)?;
        Ok(())
    }
}

pub fn table_column_meta(column: &str) -> Option<TableColumnMeta> {
    let (quantity_id, label, unit, dimension, component, reduction, value_type) = match column {
        "step" => ("step", "step", "1", "count", None, None, "integer"),
        "t" | "time" => ("t", "t", "s", "time", None, None, "float"),
        "dt" | "solver_dt" => ("dt", "dt", "s", "time", None, None, "float"),
        "mx" => (
            "mx",
            "mx",
            "1",
            "normalized_magnetization",
            Some("x"),
            Some("average"),
            "float",
        ),
        "my" => (
            "my",
            "my",
            "1",
            "normalized_magnetization",
            Some("y"),
            Some("average"),
            "float",
        ),
        "mz" => (
            "mz",
            "mz",
            "1",
            "normalized_magnetization",
            Some("z"),
            Some("average"),
            "float",
        ),
        "e_ex" => ("e_ex", "E ex", "J", "energy", None, Some("sum"), "float"),
        "e_demag" => (
            "e_demag",
            "E demag",
            "J",
            "energy",
            None,
            Some("sum"),
            "float",
        ),
        "e_ext" => ("e_ext", "E ext", "J", "energy", None, Some("sum"), "float"),
        "e_drive" => (
            "e_drive",
            "E drive",
            "J",
            "energy",
            None,
            Some("sum"),
            "float",
        ),
        "e_ani" => ("e_ani", "E ani", "J", "energy", None, Some("sum"), "float"),
        "e_rotated_dmi" => (
            "e_rotated_dmi",
            "E rotated DMI",
            "J",
            "energy",
            None,
            Some("sum"),
            "float",
        ),
        "e_dmi" => ("e_dmi", "E dmi", "J", "energy", None, Some("sum"), "float"),
        "e_mel" | "E_mel" => ("e_mel", "E mel", "J", "energy", None, Some("sum"), "float"),
        "e_el" | "E_el" => ("e_el", "E el", "J", "energy", None, Some("sum"), "float"),
        "e_kin_el" | "E_kin_el" => (
            "e_kin_el",
            "E kin el",
            "J",
            "energy",
            None,
            Some("sum"),
            "float",
        ),
        "e_elec" | "E_elec" => (
            "e_elec",
            "E elec",
            "J",
            "energy",
            None,
            Some("sum"),
            "float",
        ),
        "h_piezo" | "H_piezo" => (
            "h_piezo",
            "H piezo",
            "J",
            "energy",
            None,
            Some("sum"),
            "float",
        ),
        "elastic_residual_norm" => (
            "elastic_residual_norm",
            "Elastic residual",
            "1",
            "residual",
            None,
            Some("max"),
            "float",
        ),
        "gauss_residual_norm" => (
            "gauss_residual_norm",
            "Gauss residual",
            "1",
            "residual",
            None,
            Some("max"),
            "float",
        ),
        "e_total" => (
            "e_total",
            "E total",
            "J",
            "energy",
            None,
            Some("sum"),
            "float",
        ),
        "max_dm_dt" => (
            "max_dm_dt",
            "max dm/dt",
            "1/s",
            "rate",
            None,
            Some("max"),
            "float",
        ),
        "max_h_eff" => (
            "max_h_eff",
            "max H eff",
            "A/m",
            "effective_field",
            None,
            Some("max"),
            "float",
        ),
        "max_h_demag" => (
            "max_h_demag",
            "max H demag",
            "A/m",
            "effective_field",
            None,
            Some("max"),
            "float",
        ),
        "max_torque" | "max_torque_Apm" => (
            "max_torque",
            "max torque",
            "A/m",
            "effective_field",
            None,
            Some("max"),
            "float",
        ),
        "max_torque_T" => (
            "max_torque_T",
            "max torque (T)",
            "T",
            "effective_field",
            None,
            Some("max"),
            "float",
        ),
        "mtj_resistance" | "mtj_resistance_ohm" => (
            "mtj_resistance",
            "MTJ resistance",
            "Ohm",
            "resistance",
            None,
            None,
            "float",
        ),
        "mtj_conductance" | "mtj_conductance_s" => (
            "mtj_conductance",
            "MTJ conductance",
            "S",
            "conductance",
            None,
            None,
            "float",
        ),
        "mtj_voltage" | "mtj_voltage_v" => (
            "mtj_voltage",
            "MTJ voltage",
            "V",
            "voltage",
            None,
            None,
            "float",
        ),
        "mtj_current" | "mtj_current_a" => (
            "mtj_current",
            "MTJ current",
            "A",
            "current",
            None,
            None,
            "float",
        ),
        "mtj_tmr" => (
            "mtj_tmr",
            "MTJ TMR",
            "1",
            "dimensionless",
            None,
            None,
            "float",
        ),
        "mtj_joule_power" | "mtj_joule_power_w" => (
            "mtj_joule_power",
            "MTJ Joule power",
            "W",
            "power",
            None,
            None,
            "float",
        ),
        "mtj_breakdown_ratio" => (
            "mtj_breakdown_ratio",
            "MTJ breakdown ratio",
            "1",
            "dimensionless",
            None,
            Some("max"),
            "float",
        ),
        "spin_diode_rectified_voltage" | "spin_diode_rectified_voltage_v" => (
            "spin_diode_rectified_voltage",
            "Spin-diode V_rec",
            "V",
            "voltage",
            None,
            None,
            "float",
        ),
        "spin_diode_in_phase" | "spin_diode_in_phase_v" => (
            "spin_diode_in_phase",
            "Spin-diode in-phase",
            "V",
            "voltage",
            None,
            None,
            "float",
        ),
        "spin_diode_quadrature" | "spin_diode_quadrature_v" => (
            "spin_diode_quadrature",
            "Spin-diode quadrature",
            "V",
            "voltage",
            None,
            None,
            "float",
        ),
        "spin_diode_sensitivity" | "spin_diode_sensitivity_v_per_w" => (
            "spin_diode_sensitivity",
            "Spin-diode sensitivity",
            "V/W",
            "sensitivity",
            None,
            None,
            "float",
        ),
        "vortex_core_state" => (
            "vortex_core_state",
            "Vortex core polarity",
            "1",
            "dimensionless",
            None,
            None,
            "integer",
        ),
        "vortex_core_x_m" => (
            "vortex_core_x_m",
            "Vortex core x",
            "m",
            "length",
            Some("x"),
            None,
            "float",
        ),
        "vortex_core_y_m" => (
            "vortex_core_y_m",
            "Vortex core y",
            "m",
            "length",
            Some("y"),
            None,
            "float",
        ),
        "vortex_core_polarity" => (
            "vortex_core_polarity",
            "Vortex core polarity",
            "1",
            "dimensionless",
            None,
            None,
            "integer",
        ),
        "vortex_core_chirality" => (
            "vortex_core_chirality",
            "Vortex core chirality",
            "1",
            "dimensionless",
            None,
            None,
            "integer",
        ),
        "vortex_core_radius_m" => (
            "vortex_core_radius_m",
            "Vortex core radius",
            "m",
            "length",
            None,
            None,
            "float",
        ),
        "vortex_core_local_energy" | "vortex_core_local_energy_j" => (
            "vortex_core_local_energy",
            "Vortex core local energy",
            "J",
            "energy",
            None,
            Some("sum"),
            "float",
        ),
        _ => return None,
    };
    Some(TableColumnMeta {
        column_id: quantity_id.to_string(),
        quantity_id: quantity_id.to_string(),
        label: label.to_string(),
        unit: unit.to_string(),
        dimension: dimension.to_string(),
        component: component.map(str::to_string),
        reduction: reduction.map(str::to_string),
        value_type: value_type.to_string(),
        scope: "global".to_string(),
        object_id: None,
        expression_id: None,
        weighting: None,
    })
}

fn table_expression_columns(expression: &str) -> Result<Vec<TableColumnMeta>, String> {
    let parts = expression.split('.').collect::<Vec<_>>();
    if parts.len() < 2 || parts.len() > 3 || parts[0].is_empty() || parts[1] != "m" {
        return Err(format!(
            "unsupported table expression '{expression}'; expected object.m or object.m.x/y/z"
        ));
    }
    let components = match parts.get(2).copied() {
        None => vec!["x", "y", "z"],
        Some(component @ ("x" | "y" | "z")) => vec![component],
        Some(_) => {
            return Err(format!(
                "unsupported table expression '{expression}'; magnetization component must be x, y, or z"
            ));
        }
    };
    Ok(components
        .into_iter()
        .map(|component| TableColumnMeta {
            column_id: format!("{}.m{}", parts[0], component),
            quantity_id: "m".to_string(),
            label: format!("{} m{}", parts[0], component),
            unit: "1".to_string(),
            dimension: "normalized_magnetization".to_string(),
            component: Some(component.to_string()),
            reduction: Some("average".to_string()),
            value_type: "float".to_string(),
            scope: "object".to_string(),
            object_id: Some(parts[0].to_string()),
            expression_id: Some(expression.to_string()),
            weighting: Some("Ms_times_measure".to_string()),
        })
        .collect())
}

pub fn table_column_value(stats: &StepStats, column: &str) -> Result<f64, String> {
    Ok(match column {
        "step" => stats.step as f64,
        "t" | "time" => stats.time,
        "dt" | "solver_dt" => stats.dt,
        "mx" => stats.mx,
        "my" => stats.my,
        "mz" => stats.mz,
        "e_ex" => stats.e_ex,
        "e_demag" => stats.e_demag,
        "e_ext" => stats.e_ext,
        "e_drive" => stats.e_drive,
        "e_ani" => stats.e_ani,
        "e_rotated_dmi" => stats.e_rotated_dmi,
        "e_dmi" => stats.e_dmi,
        "e_mel" | "E_mel" => stats.e_mel,
        "e_el" | "E_el" => stats.e_el,
        "e_kin_el" | "E_kin_el" => stats.e_kin_el,
        "e_elec" | "E_elec" => stats.e_elec,
        "h_piezo" | "H_piezo" => stats.h_piezo,
        "elastic_residual_norm" => stats.elastic_residual_norm,
        "gauss_residual_norm" => stats.gauss_residual_norm,
        "e_total" => stats.e_total,
        "max_dm_dt" => stats.max_dm_dt,
        "max_h_eff" => stats.max_h_eff,
        "max_h_demag" => stats.max_h_demag,
        "max_torque" | "max_torque_Apm" => stats.max_torque_Apm,
        "max_torque_T" => stats.max_torque_T,
        "mtj_resistance" | "mtj_resistance_ohm" => stats
            .mtj_electrical
            .map_or(f64::NAN, |e| e.mtj_resistance_ohm),
        "mtj_conductance" | "mtj_conductance_s" => stats
            .mtj_electrical
            .map_or(f64::NAN, |e| e.mtj_conductance_s),
        "mtj_voltage" | "mtj_voltage_v" => stats
            .mtj_electrical
            .map_or(f64::NAN, |e| e.mtj_voltage_v),
        "mtj_current" | "mtj_current_a" => stats
            .mtj_electrical
            .map_or(f64::NAN, |e| e.mtj_current_a),
        "mtj_tmr" => stats
            .mtj_electrical
            .map_or(f64::NAN, |e| e.mtj_tmr_ratio),
        "mtj_joule_power" | "mtj_joule_power_w" => stats
            .mtj_electrical
            .map_or(f64::NAN, |e| e.mtj_joule_power_w),
        "mtj_breakdown_ratio" => stats
            .mtj_electrical
            .map_or(f64::NAN, |e| e.mtj_breakdown_ratio),
        "spin_diode_rectified_voltage" | "spin_diode_rectified_voltage_v" => stats
            .mtj_electrical
            .map_or(f64::NAN, |e| e.spin_diode_rectified_voltage_v),
        "spin_diode_in_phase" | "spin_diode_in_phase_v" => stats
            .mtj_electrical
            .map_or(f64::NAN, |e| e.spin_diode_in_phase_v),
        "spin_diode_quadrature" | "spin_diode_quadrature_v" => stats
            .mtj_electrical
            .map_or(f64::NAN, |e| e.spin_diode_quadrature_v),
        "spin_diode_sensitivity" | "spin_diode_sensitivity_v_per_w" => stats
            .mtj_electrical
            .map_or(f64::NAN, |e| e.spin_diode_sensitivity_v_per_w),
        "vortex_core_state" | "vortex_core_polarity" => stats
            .vortex_core
            .map_or(f64::NAN, |v| v.polarity as f64),
        "vortex_core_x_m" => stats.vortex_core.map_or(f64::NAN, |v| v.x_m),
        "vortex_core_y_m" => stats.vortex_core.map_or(f64::NAN, |v| v.y_m),
        "vortex_core_chirality" => stats
            .vortex_core
            .map_or(f64::NAN, |v| v.chirality as f64),
        "vortex_core_radius_m" => stats.vortex_core.map_or(f64::NAN, |v| v.core_radius_m),
        "vortex_core_local_energy" | "vortex_core_local_energy_j" => stats
            .vortex_core
            .map_or(f64::NAN, |v| v.core_local_energy_j),
        _ => return Err(format!("unsupported table column '{column}'")),
    })
}

fn table_column_value_for_meta(stats: &StepStats, column: &TableColumnMeta) -> Result<f64, String> {
    if let (Some(object_id), Some(component)) = (&column.object_id, &column.component) {
        let key = format!("m{component}");
        let values = stats.per_object_scalars.get(object_id).or_else(|| {
            (stats.per_object_scalars.len() == 1)
                .then(|| stats.per_object_scalars.get("free"))
                .flatten()
        });
        return values
            .and_then(|values| values.get(&key))
            .copied()
            .ok_or_else(|| {
                format!(
                    "table expression '{}' has no scoped sample for object '{}'",
                    column.expression_id.as_deref().unwrap_or(&column.column_id),
                    object_id
                )
            });
    }
    table_column_value(stats, &column.column_id)
}

fn write_table_csv(path: &Path, columns: &[TableColumnMeta], rows: &[TableRow]) -> io::Result<()> {
    let mut file = fs::File::create(path)?;
    for (index, column) in columns.iter().enumerate() {
        if index > 0 {
            write!(file, ",")?;
        }
        write!(file, "{}", column.column_id)?;
    }
    writeln!(file)?;
    for row in rows {
        for (index, value) in row.values.iter().enumerate() {
            if index > 0 {
                write!(file, ",")?;
            }
            write!(file, "{value:.15e}")?;
        }
        writeln!(file)?;
    }
    Ok(())
}

fn write_table_json(path: &Path, rows: &[TableRow]) -> io::Result<()> {
    let rows_json = rows
        .iter()
        .map(|row| {
            serde_json::json!({
                "cursor": row.cursor,
                "sample_policy": row.sample_policy,
                "values": row.values,
            })
        })
        .collect::<Vec<_>>();
    fs::write(
        path,
        serde_json::to_string_pretty(&serde_json::json!({ "rows": rows_json }))?,
    )
}

fn write_schema_json(path: &Path, config: &TableAutosaveConfig) -> io::Result<()> {
    let columns = config
        .columns
        .iter()
        .map(|column| {
            serde_json::json!({
                "column_id": column.column_id,
                "quantity_id": column.quantity_id,
                "label": column.label,
                "unit": column.unit,
                "dimension": column.dimension,
                "component": column.component,
                "reduction": column.reduction,
                "value_type": column.value_type,
                "scope": column.scope,
                "object_id": column.object_id,
                "expression_id": column.expression_id,
                "weighting": column.weighting,
            })
        })
        .collect::<Vec<_>>();
    let mut schema = serde_json::json!({
        "kind": "table_autosave.schema",
        "table_id": config.table_id,
        "columns": columns,
    });
    let cadence = match &config.cadence {
        TableAutosaveCadence::SimulationTime { sample_period_s } => {
            schema
                .as_object_mut()
                .expect("table schema must be an object")
                .insert("sample_period_s".into(), serde_json::json!(sample_period_s));
            serde_json::json!({"kind": "simulation_time", "sample_period_s": sample_period_s})
        }
        TableAutosaveCadence::AcceptedSteps { every_steps } => {
            serde_json::json!({"kind": "accepted_steps", "every_steps": every_steps})
        }
    };
    schema
        .as_object_mut()
        .expect("table schema must be an object")
        .insert("cadence".into(), cadence);
    if let Some(sampling_resolution) = config.sampling_resolution.as_ref() {
        schema
            .as_object_mut()
            .expect("table schema must be an object")
            .insert("sampling_resolution".into(), sampling_resolution.clone());
    }
    fs::write(path, serde_json::to_string_pretty(&schema)?)
}

#[cfg(test)]
mod tests {
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::*;
    use crate::relaxation::direct_minimizer::apply_direct_minimizer_step_metrics;

    fn stats(step: u64, time: f64) -> StepStats {
        StepStats {
            step,
            time,
            dt: 1e-12,
            mx: 0.1 * step as f64,
            my: 0.2 * step as f64,
            mz: 0.9,
            e_ex: 1.0,
            e_demag: 2.0,
            e_ext: 3.0,
            e_ani: 0.4,
            e_dmi: 0.5,
            e_total: step as f64,
            max_dm_dt: 0.01,
            max_h_eff: 100.0,
            max_h_demag: 10.0,
            max_torque_Apm: 2.0,
            max_torque_T: 0.002,
            ..StepStats::default()
        }
    }

    fn config(period: f64) -> TableAutosaveConfig {
        TableAutosaveConfig::from_ir(&fullmag_ir::TableAutosaveIR {
            kind: "table_autosave".to_string(),
            table_id: DEFAULT_TABLE_ID.to_string(),
            sample_period_s: Some(period),
            sample_period_policy: None,
            resolved_sample_period_s: None,
            every_steps: None,
            quantities: DEFAULT_TABLE_COLUMNS
                .iter()
                .map(|value| value.to_string())
                .collect(),
            expressions: Vec::new(),
        })
        .expect("default table config should resolve")
    }

    #[test]
    fn table_store_appends_on_simulation_time_cadence() {
        let mut store = TableStore::new(config(1e-12));

        assert!(store.append_if_due(&stats(0, 0.0)).unwrap());
        assert!(!store.append_if_due(&stats(1, 0.5e-12)).unwrap());
        assert!(store.append_if_due(&stats(2, 1.2e-12)).unwrap());

        let window = store.window_after(None, None);
        assert_eq!(window.revision, 2);
        assert_eq!(window.rows[0].values[0], 0.0);
        assert_eq!(window.rows[1].values[1], 1.2e-12);
        assert_eq!(
            window.rows[1].sample_policy.as_deref(),
            Some("coalesced_to_step")
        );
    }

    #[test]
    fn final_time_skips_repeated_samples_and_keeps_short_mechanical_intervals() {
        let origin = 3.25e-22;
        let dt = 1e-22;
        let mut store = TableStore::new(config(2.0 * dt));
        let clock = FieldScheduleClock::Mechanics(origin);
        assert!(store.append_if_due_on_clock(&stats(10, origin), clock).unwrap());
        assert!(!store.append_final_if_needed(&stats(10, origin + dt)).unwrap());
        assert!(!store.append_final_if_needed(&stats(11, origin.next_up())).unwrap());
        assert!(!store.append_if_due_on_clock(&stats(11, origin + dt), clock).unwrap());
        assert!(store.append_final_if_needed(&stats(11, origin + dt)).unwrap());
        assert!(!store.append_final_if_needed(&stats(11, origin + dt)).unwrap());
        assert_eq!(store.revision(), 2);
    }

    #[test]
    fn coupled_fdm_table_does_not_consume_a_short_deadline_at_initialization() {
        let dt = 1.0e-22;
        let mut store = TableStore::new(config(2.0 * dt));
        for step in 0..=6 {
            assert_eq!(
                store
                    .append_if_due_on_clock(&stats(step, step as f64 * dt), FieldScheduleClock::Mechanics(0.0))
                    .unwrap(),
                step % 2 == 0,
                "unexpected table cadence at step {step}",
            );
        }
        let window = store.window_after(None, None);
        let times: Vec<_> = window.rows.iter().map(|row| row.values[1]).collect();
        assert_eq!(times, [0.0, 2.0 * dt, 4.0 * dt, 6.0 * dt]);
    }

    #[test]
    fn coupled_fdm_table_keeps_its_phase_after_a_late_first_sample() {
        let dt = 1e-22;
        let origin = 3.25 * dt;
        let mut store = TableStore::new(config(2.0 * dt));
        let clock = FieldScheduleClock::Mechanics(origin);
        for (step, due) in [(1, true), (2, true), (3, false), (4, true)] {
            let row = stats(step, origin + step as f64 * dt);
            assert_eq!(store.append_if_due_on_clock(&row, clock).unwrap(), due, "step {step}");
        }
    }

    #[test]
    fn coupled_fdm_table_uses_the_absolute_initial_time_as_its_origin() {
        let dt = 1e-17;
        let origin = 3.25 * dt;
        let mut store = TableStore::new(config(2.0 * dt));
        for step in 0..=4 {
            let row = stats(step, origin + step as f64 * dt);
            assert_eq!(
                store.append_if_due_on_clock(&row, FieldScheduleClock::Mechanics(origin)).unwrap(),
                step % 2 == 0,
            );
        }
    }

    #[test]
    fn table_store_preserves_long_presampled_picosecond_trace() {
        let mut store = TableStore::new(config(2e-12));
        let mut time = 0.0;
        for step in 0..=24_000 {
            if step % 2 == 0 {
                assert!(
                    store.append_if_due(&stats(step, time)).unwrap(),
                    "scheduled scalar sample at step {step} must be retained"
                );
            }
            time += 1e-12;
        }
        assert_eq!(store.revision(), 12_001);
    }

    #[test]
    fn fem_terminal_tick_uses_the_stage_end_once() {
        let end = 70e-12_f64;
        let period = 10e-12_f64;
        let early = end.next_down().next_down().next_down();
        assert_eq!(7.0 * period, end.next_down());
        let clock = FieldScheduleClock::Fem { origin: 0.0, offset: 0.0, end, resumed_at: None };
        let mut table = TableStore::new(config(period));
        let mut field = 0.0;
        for i in 0..7 {
            let time = i as f64 * period;
            assert!(table.append_if_due_on_clock(&stats(10 * i, time), clock).unwrap());
            assert!(clock.advance_autosave_if_due(&mut field, period, time));
        }
        assert_eq!(field, end);
        assert!(!clock.advance_autosave_if_due(&mut field, period, early));
        assert!(!table.append_if_due_on_clock(&stats(70, early), clock).unwrap());
        assert!(clock.advance_autosave_if_due(&mut field, period, end));
        assert!(table.append_if_due_on_clock(&stats(71, end), clock).unwrap());
        assert!(!table.append_final_if_needed(&stats(71, end)).unwrap());
        assert_eq!(table.revision(), 8);

        let mut distinct = TableStore::new(config(early));
        assert!(distinct.append_if_due_on_clock(&stats(0, 0.0), clock).unwrap());
        assert!(distinct.append_if_due_on_clock(&stats(70, early), clock).unwrap());
        assert!(distinct.append_final_if_needed(&stats(71, end)).unwrap());
        assert_eq!(distinct.revision(), 3);
    }

    #[test]
    fn fem_terminal_tick_uses_the_absolute_end_after_a_pause() {
        let origin = 10e-12_f64;
        let period = 8e-12_f64;
        let end = origin + 2096e-12;
        let offset = origin + 2084e-12;
        let clock = FieldScheduleClock::Fem { origin, offset, end, resumed_at: None };
        let prior = origin + 261.0 * period;
        let mut early = prior;
        for _ in 0..8 {
            early += 1e-12;
        }
        assert_eq!(origin + 262.0 * period, end.next_down());
        assert_eq!(early, end.next_down().next_down().next_down());

        let mut table = TableStore::new(config(period));
        let mut field = prior - offset;
        assert!(table.append_if_due_on_clock(&stats(4, prior - offset), clock).unwrap());
        assert!(clock.advance_autosave_if_due(&mut field, period, prior - offset));
        assert_eq!(field, end - offset);
        assert!(!clock.advance_autosave_if_due(&mut field, period, early - offset));
        assert!(!table.append_if_due_on_clock(&stats(12, early - offset), clock).unwrap());
        assert!(clock.due_through(early.next_up() - offset, period) >= field);
        assert!(clock.advance_autosave_if_due(&mut field, period, end - offset));
        assert!(table.append_if_due_on_clock(&stats(13, early.next_up() - offset), clock).unwrap());
        assert!(!table.append_final_if_needed(&stats(14, end - offset)).unwrap());
        assert_eq!(table.revision(), 2);
    }

    #[test]
    fn fem_table_keeps_a_real_last_interval_without_sampling_the_end_early() {
        let end = 2e-12 + 5e-19;
        let clock = FieldScheduleClock::Fem { origin: 0.0, offset: 0.0, end, resumed_at: None };
        for (period, due) in [(end, false), (2e-12, true)] {
            let mut store = TableStore::new(config(period));
            assert!(store.append_if_due_on_clock(&stats(0, 0.0), clock).unwrap());
            assert_eq!(store.append_if_due_on_clock(&stats(2, 2e-12), clock).unwrap(), due);
            assert_eq!(store.append_if_due_on_clock(&stats(3, end), clock).unwrap(), !due);
            assert_eq!(store.append_final_if_needed(&stats(3, end)).unwrap(), due);
            assert_eq!(store.revision(), if due { 3 } else { 2 });
        }
    }

    #[test]
    fn fem_interactive_table_uses_segment_times_on_the_original_stage_grid() {
        let start = 40e-12;
        let period = 1.5e-12;
        for offset in [start, start + 0.522e-12] {
            let clock = FieldScheduleClock::Fem { origin: start, offset, end: start + 25.0 * period, resumed_at: None };
            let mut store = TableStore::new(config(period));
            if offset == start {
                assert!(store.append_if_due_on_clock(&stats(1, 0.1e-12), clock).unwrap());
            }
            for i in 1..=25 {
                let tick = (start + i as f64 * period) - offset;
                assert!(store.append_if_due_on_clock(&stats(2 * i, tick), clock).unwrap());
                assert!(!store.append_if_due_on_clock(&stats(2 * i + 1, tick + 0.1e-12), clock).unwrap());
            }
        }
    }

    #[test]
    fn fem_table_of_a_rebuilt_segment_starts_at_the_next_grid_tick() {
        // Pause between two ticks, and exactly on a tick that is already stored.
        for (start, ticks) in [(166.5e-12, vec![168e-12, 176e-12]), (168e-12, vec![176e-12])] {
            let clock = FieldScheduleClock::Fem {
                origin: 0.0, offset: 0.0, end: 180e-12, resumed_at: Some(start),
            };
            let mut table = TableStore::new(config(8e-12));
            let mut stored = Vec::new();
            let steps = ((180e-12 - start) / 0.5e-12_f64).round() as u64;
            for step in 1..=steps {
                let time = start + step as f64 * 0.5e-12;
                if table.append_if_due_on_clock(&stats(step, time), clock).unwrap() {
                    assert_eq!(table.last_row().unwrap().sample_policy, None);
                    stored.push(time);
                }
            }
            assert_eq!(stored.len(), ticks.len(), "{stored:?}");
            for (time, tick) in stored.iter().zip(&ticks) {
                assert!((time - tick).abs() < 1e-24, "{time} {tick}");
            }
        }
    }

    #[test]
    fn fem_table_of_a_live_segment_resumes_at_the_next_grid_tick() {
        let origin = 40e-12;
        let end = origin + 10e-12;
        // A new stage, a pause between two ticks, and a pause on a tick that is already stored.
        for (pause, ticks) in [
            (0.0, vec![0.0, 2e-12, 4e-12, 6e-12, 8e-12, 10e-12]),
            (3e-12, vec![4e-12, 6e-12, 8e-12, 10e-12]),
            (4e-12, vec![6e-12, 8e-12, 10e-12]),
        ] {
            let start = origin + pause;
            let clock = FieldScheduleClock::live_fem_segment(origin, start, end);
            let mut table = TableStore::new(config(2e-12));
            let mut stored = Vec::new();
            let steps = ((end - start) / 0.5e-12_f64).round() as u64;
            for step in 0..=steps {
                let time = step as f64 * 0.5e-12;
                if table.append_if_due_on_clock(&stats(step, time), clock).unwrap() {
                    assert_eq!(table.last_row().unwrap().sample_policy, None);
                    stored.push(pause + time);
                }
            }
            assert_eq!(stored.len(), ticks.len(), "pause {pause}: {stored:?}");
            for (time, tick) in stored.iter().zip(&ticks) {
                assert!((time - tick).abs() < 1e-24, "{time} {tick}");
            }
        }
    }

    #[test]
    fn fem_table_keeps_the_final_state_of_a_short_live_segment() {
        let clock = FieldScheduleClock::live_fem_segment(0.0, 2.5e-12, 4e-12);
        let mut table = TableStore::new(config(2e-12));
        let due = table.append_if_due_on_clock(&stats(1, 0.5e-12), clock);
        assert!(!due.unwrap());
        assert!(table.append_final_if_needed(&stats(1, 0.5e-12)).unwrap());
        assert_eq!(table.revision(), 1);
    }

    #[test]
    fn fem_table_uses_the_stage_start_after_the_first_accepted_row() {
        let clock = FieldScheduleClock::Fem { origin: 40e-12, offset: 0.0, end: 43e-12, resumed_at: None };
        let mut store = TableStore::new(config(1.5e-12));
        assert!(store.append_if_due_on_clock(&stats(1, 40.1e-12), clock).unwrap());
        assert!(!store.append_if_due_on_clock(&stats(2, 40.522e-12), clock).unwrap());
        assert!(store.append_if_due_on_clock(&stats(3, 41.5e-12), clock).unwrap());
        assert!(!store.append_if_due_on_clock(&stats(4, 42.084e-12), clock).unwrap());
        assert!(store.append_if_due_on_clock(&stats(5, 43e-12), clock).unwrap());
    }

    #[test]
    fn table_store_uses_output_clock_tolerance_without_interpolating() {
        let mut store = TableStore::new(config(2e-12));
        assert!(store.append_if_due(&stats(0, 0.0)).unwrap());
        assert!(!store.append_if_due(&stats(1, 1e-12)).unwrap());
        let scheduled_time = 2e-12 - crate::schedules::OUTPUT_TIME_TOLERANCE * 0.5;
        assert!(store.append_if_due(&stats(2, scheduled_time)).unwrap());
        assert!(!store.append_if_due(&stats(2, scheduled_time)).unwrap());
        let window = store.window_after(None, None);
        assert_eq!(window.rows.len(), 2);
        assert_eq!(window.rows[1].values[1], scheduled_time);
        assert_eq!(window.rows[1].sample_policy, None);
    }

    #[test]
    fn table_store_persists_averaged_components_from_accepted_direct_step() {
        let mut stats = StepStats::default();
        apply_direct_minimizer_step_metrics(
            &mut stats,
            1,
            0.25,
            &[[1.0, 0.0, 0.0], [0.0, 0.0, 1.0]],
            &[[0.0, 0.0, 0.0], [0.0, 0.0, 0.0]],
            None,
            None,
        );
        let mut store = TableStore::new(config(1e-12));

        assert!(store.append_if_due(&stats).unwrap());
        let values = &store
            .last_row()
            .expect("accepted step must be stored")
            .values;
        assert_eq!(&values[2..5], &[0.5, 0.0, 0.5]);
    }

    #[test]
    fn table_store_appends_initial_periodic_and_final_accepted_steps() {
        let config = TableAutosaveConfig::from_ir(&fullmag_ir::TableAutosaveIR {
            kind: "table_autosave".to_string(),
            table_id: DEFAULT_TABLE_ID.to_string(),
            sample_period_s: None,
            sample_period_policy: None,
            resolved_sample_period_s: None,
            every_steps: Some(10),
            quantities: vec!["step".to_string(), "mx".to_string()],
            expressions: Vec::new(),
        })
        .expect("accepted-step table config should resolve");
        let mut store = TableStore::new(config);

        for step in 0..=23 {
            store.append_if_due(&stats(step, 0.0)).unwrap();
            assert!(!store.append_if_due(&stats(step, 0.0)).unwrap());
        }
        assert!(store.append_final_if_needed(&stats(23, 0.0)).unwrap());
        assert!(!store.append_final_if_needed(&stats(23, 0.0)).unwrap());

        let window = store.window_after(None, None);
        assert_eq!(window.rows.len(), 4);
        assert_eq!(
            window
                .rows
                .iter()
                .map(|row| row.values[0] as u64)
                .collect::<Vec<_>>(),
            vec![0, 10, 20, 23],
        );
    }

    #[test]
    fn accepted_step_cadence_keeps_nondivisible_terminal_step_without_synthetic_rows() {
        let config = TableAutosaveConfig::from_ir(&fullmag_ir::TableAutosaveIR {
            kind: "table_autosave".to_string(),
            table_id: DEFAULT_TABLE_ID.to_string(),
            sample_period_s: None,
            sample_period_policy: None,
            resolved_sample_period_s: None,
            every_steps: Some(100),
            quantities: vec!["step".to_string(), "mx".to_string()],
            expressions: Vec::new(),
        })
        .expect("accepted-step table config should resolve");
        let mut store = TableStore::new(config);

        assert!(store.append_if_due(&stats(0, 0.0)).unwrap());
        assert!(store.append_final_if_needed(&stats(271, 0.0)).unwrap());
        assert!(!store.append_final_if_needed(&stats(271, 0.0)).unwrap());

        let rows = store.window_after(None, None).rows;
        assert_eq!(
            rows.iter()
                .map(|row| row.values[0] as u64)
                .collect::<Vec<_>>(),
            vec![0, 271],
            "direct minimizers publish the initial and actual terminal states only"
        );
        assert_eq!(
            rows[1].sample_policy.as_deref(),
            Some("final_accepted_state")
        );
    }

    #[test]
    fn regional_drive_energy_is_a_supported_table_quantity() {
        let config = TableAutosaveConfig::from_ir(&fullmag_ir::TableAutosaveIR {
            kind: "table_autosave".to_string(),
            table_id: DEFAULT_TABLE_ID.to_string(),
            sample_period_s: Some(1e-12),
            sample_period_policy: None,
            resolved_sample_period_s: None,
            every_steps: None,
            quantities: vec!["e_drive".to_string()],
            expressions: Vec::new(),
        })
        .expect("regional drive energy should be accepted");
        assert_eq!(config.columns[0].quantity_id, "e_drive");
        let mut step = stats(1, 1e-12);
        step.e_drive = -7.5e-20;
        assert_eq!(table_column_value(&step, "e_drive").unwrap(), -7.5e-20);
    }

    #[test]
    fn rotated_dmi_energy_is_a_supported_table_quantity() {
        let config = TableAutosaveConfig::from_ir(&fullmag_ir::TableAutosaveIR {
            kind: "table_autosave".to_string(),
            table_id: DEFAULT_TABLE_ID.to_string(),
            sample_period_s: Some(1e-12),
            sample_period_policy: None,
            resolved_sample_period_s: None,
            every_steps: None,
            quantities: vec!["e_rotated_dmi".to_string()],
            expressions: Vec::new(),
        })
        .expect("rotated DMI energy should be accepted");
        assert_eq!(config.columns[0].quantity_id, "e_rotated_dmi");
        let mut step = stats(1, 1e-12);
        step.e_rotated_dmi = 4.0e-20;
        assert_eq!(table_column_value(&step, "e_rotated_dmi").unwrap(), 4.0e-20);
    }

    #[test]
    fn object_m_expression_expands_and_uses_the_scoped_moment_average() {
        let config = TableAutosaveConfig::from_ir(&fullmag_ir::TableAutosaveIR {
            kind: "table_autosave".to_string(),
            table_id: DEFAULT_TABLE_ID.to_string(),
            sample_period_s: Some(1e-12),
            sample_period_policy: None,
            resolved_sample_period_s: None,
            every_steps: None,
            quantities: vec!["step".to_string()],
            expressions: vec!["disk.m".to_string()],
        })
        .expect("object magnetization expression should resolve");
        assert_eq!(
            config
                .columns
                .iter()
                .map(|column| column.column_id.as_str())
                .collect::<Vec<_>>(),
            vec!["step", "disk.mx", "disk.my", "disk.mz"]
        );
        let mut step = stats(2, 2e-12);
        step.per_object_scalars.insert(
            "disk".to_string(),
            std::collections::HashMap::from([
                ("mx".to_string(), 0.25),
                ("my".to_string(), 0.5),
                ("mz".to_string(), 0.75),
            ]),
        );
        let mut store = TableStore::new(config);
        assert!(store.append_if_due(&step).unwrap());
        assert_eq!(
            &store.last_row().expect("table row").values,
            &[2.0, 0.25, 0.5, 0.75]
        );
    }

    #[test]
    fn auto_sampling_unresolved_table_is_rejected_before_writer_construction() {
        let error = TableAutosaveConfig::from_ir(&fullmag_ir::TableAutosaveIR {
            kind: "table_autosave".to_string(),
            table_id: DEFAULT_TABLE_ID.to_string(),
            sample_period_s: None,
            sample_period_policy: Some(fullmag_ir::SamplingPeriodPolicyIR::AutoSincCutoff {
                nyquist_guard_factor: fullmag_ir::AUTO_SINC_NYQUIST_GUARD_FACTOR,
            }),
            resolved_sample_period_s: None,
            every_steps: None,
            quantities: vec!["t".to_string(), "my".to_string()],
            expressions: Vec::new(),
        })
        .expect_err("unresolved automatic table cadence must fail closed");

        assert!(error.contains("unresolved automatic sampling"));
    }

    #[test]
    fn table_store_returns_cursor_windows_and_resync_signal() {
        let mut store = TableStore::new(config(1e-12));
        for step in 0..5 {
            assert!(store
                .append_if_due(&stats(step, step as f64 * 1e-12))
                .unwrap());
        }

        let window = store.window_after(Some(2), Some(2));
        assert_eq!(window.cursor_start, 3);
        assert_eq!(window.cursor_end, 4);
        assert_eq!(window.returned_rows, 2);
        assert!(!window.resync_required);

        let stale = store.window_after(Some(20), Some(2));
        assert_eq!(stale.returned_rows, 0);
        assert!(stale.resync_required);
    }

    #[test]
    fn table_store_writes_csv_json_and_schema_artifacts() {
        let mut store = TableStore::new(config(1e-12));
        assert!(store.append_if_due(&stats(0, 0.0)).unwrap());

        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock should be after UNIX_EPOCH")
            .as_nanos();
        let artifact_dir = std::env::temp_dir().join(format!(
            "fullmag-table-autosave-{}-{stamp}",
            std::process::id()
        ));
        store
            .write_artifacts(&artifact_dir)
            .expect("table artifacts should write");

        let table_dir = artifact_dir.join("tables").join(DEFAULT_TABLE_ID);
        assert!(table_dir.join("table.csv").exists());
        assert!(table_dir.join("table.json").exists());
        assert!(table_dir.join("schema.json").exists());
        let schema: serde_json::Value = serde_json::from_slice(
            &fs::read(table_dir.join("schema.json")).expect("schema artifact should be readable"),
        )
        .expect("schema artifact should be JSON");
        assert_eq!(schema["table_id"], "default");
        assert_eq!(schema["sample_period_s"], 1e-12);

        fs::remove_dir_all(artifact_dir).expect("temp artifacts should be removable");
    }

    #[test]
    fn auto_sampling_schema_preserves_complete_planner_resolution() {
        let resolution = serde_json::json!({
            "schema_version": "sampling_resolution.v1",
            "requested_policy": {
                "kind": "auto_sinc_cutoff",
                "nyquist_guard_factor": 1.3
            },
            "sample_period_s": 7.692307692307691e-11,
            "maximum_cutoff_hz": 5.0e9,
            "nyquist_guard_factor": 1.3,
            "target_nyquist_hz": 6.5e9,
            "sampling_frequency_hz": 13.0e9,
            "source_drive_ids": ["k0-sinc-antenna"],
            "target_stage_id": "excite"
        });
        let store = TableStore::new(
            config(1.0 / 13.0e9).with_sampling_resolution(Some(resolution.clone())),
        );
        let artifact_dir = std::env::temp_dir().join(format!(
            "fullmag-table-auto-provenance-{}",
            std::process::id()
        ));

        store
            .write_artifacts(&artifact_dir)
            .expect("table schema should write");

        let schema: serde_json::Value = serde_json::from_slice(
            &fs::read(
                artifact_dir
                    .join("tables")
                    .join(DEFAULT_TABLE_ID)
                    .join("schema.json"),
            )
            .expect("schema artifact should be readable"),
        )
        .expect("schema artifact should be JSON");
        assert_eq!(schema["sampling_resolution"], resolution);
        let _ = fs::remove_dir_all(artifact_dir);
    }

    #[test]
    fn explicit_sampling_schema_omits_automatic_resolution() {
        let store = TableStore::new(config(1.0e-12));
        let artifact_dir = std::env::temp_dir().join(format!(
            "fullmag-table-explicit-provenance-{}",
            std::process::id()
        ));

        store
            .write_artifacts(&artifact_dir)
            .expect("explicit table schema should write");

        let schema: serde_json::Value = serde_json::from_slice(
            &fs::read(
                artifact_dir
                    .join("tables")
                    .join(DEFAULT_TABLE_ID)
                    .join("schema.json"),
            )
            .expect("schema artifact should be readable"),
        )
        .expect("schema artifact should be JSON");
        assert!(schema.get("sampling_resolution").is_none());
        let _ = fs::remove_dir_all(artifact_dir);
    }
}
