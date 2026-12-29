#![allow(non_snake_case)]

//! Online Hysteresis Supervisor engine:
//! - Structured event/summary artifacts & non-blocking live JSONL sidecar
//! - Pre-allocated zero-allocation CPU host ring buffer & logical slot ring tracker
//! - Bit-identical Philox-4x32-10 + low-k PBC periodic mode Rayon perturbation
//! - O(1) exact Zeeman-shifted energy monotonicity, stall, overshoot/jump,
//!   anti-aligned saddle lock-in, and flat-plateau acceleration detectors
//! - Adaptive monotonic branch cursor preserving exact pinned milestones (e.g. 0.0 mT)

use std::collections::VecDeque;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use fullmag_ir::{
    AdaptiveFieldStepIR, BackendPlanIR, FieldWindowIR, MinorLoopIR, ModelRealismPolicyIR,
    PlannedHysteresisSupervisorIR, RelaxStopIR, RelaxationAlgorithmIR, RelaxationControlIR,
    SettleStepIR, ToolPolicyIR,
};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::types::{RunError, StepStats};
use crate::MU0;

pub const HYSTERESIS_SUPERVISOR_LOG_SCHEMA_VERSION: &str = "fullmag.hysteresis_supervisor_log.v1";
pub const HYSTERESIS_SUPERVISOR_SUMMARY_SCHEMA_VERSION: &str =
    "fullmag.hysteresis_supervisor_summary.v1";
pub const HYSTERESIS_SUPERVISOR_LOG_FILENAME: &str = "hysteresis_supervisor_log.json";
pub const HYSTERESIS_SUPERVISOR_SUMMARY_FILENAME: &str = "hysteresis_supervisor_summary.json";
pub const HYSTERESIS_SUPERVISOR_LIVE_JSONL_FILENAME: &str = "hysteresis_supervisor_live.jsonl";
pub const HYSTERESIS_SUPERVISOR_LIVE_JSONL_ENV: &str = "FULLMAG_HYSTERESIS_SUPERVISOR_LIVE_JSONL";
pub const HYSTERESIS_SUPERVISOR_DISABLE_RESTART_AUTO_ENV: &str =
    "FULLMAG_HYSTERESIS_SUPERVISOR_DISABLE_RESTART_AUTO";

/// Matches `FULLMAG_{FDM,FEM}_SUPERVISOR_MAX_RING_SLOTS`.
pub const HYSTERESIS_SUPERVISOR_MAX_RING_SLOTS: u32 = 5;
/// Matches `FULLMAG_{FDM,FEM}_SUPERVISOR_PERTURB_RANDOM_TRANSVERSE`.
pub const HYSTERESIS_SUPERVISOR_PERTURB_RANDOM_TRANSVERSE: u32 = 1 << 0;
/// Matches `FULLMAG_{FDM,FEM}_SUPERVISOR_PERTURB_LOW_K_PERIODIC`.
pub const HYSTERESIS_SUPERVISOR_PERTURB_LOW_K_PERIODIC: u32 = 1 << 1;

/// Relative tolerance for Detector 1 (Energy Monotonicity Guard).
pub const ENERGY_MONOTONICITY_REL_TOL: f64 = 1.0e-6;
/// Relative structural energy threshold for Detector 5 (Flat Plateau Accelerator).
pub const FLAT_STRUCTURAL_ENERGY_REL_TOL: f64 = 0.005;
/// Anti-alignment threshold `m_avg . h_hat < -0.95` for Detector 4 (Saddle Lock-In).
pub const SADDLE_ANTI_ALIGN_THRESHOLD: f64 = -0.95;
/// Uniformity threshold `||m_avg||_2 > 0.97` for Detector 4 (Saddle Lock-In).
pub const SADDLE_UNIFORMITY_THRESHOLD: f64 = 0.97;

const FIELD_MATCH_EPS_MT: f64 = 1.0e-9;

// ---------------------------------------------------------------------------
// Public Artifact & Live Event Schemas (Board #9 Contract)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct HysteresisSupervisorEventMetrics {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dm: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub angle_deg: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub e_ex_j: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub e_demag_j: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub e_ani_j: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub e_dmi_j: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub e_zeeman_j: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub e_tot_j: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub e_base_j: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub e_probe_j: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delta_e_tot_j: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delta_e_ex_j: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delta_e_demag_j: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delta_e_ani_j: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delta_e_dmi_j: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delta_e_zeeman_j: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delta_e_struct_rel: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_torque: Option<f64>,
    /// Smallest eigenvalue of the tangent-space energy Hessian, in field units.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lambda_min_apm: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lambda_residual_apm: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lambda_tolerance_apm: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hessian_applications: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stability_verdict: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[allow(non_snake_case)]
pub struct HysteresisSupervisorEvent {
    pub schema_version: String,
    pub seq: u64,
    pub timestamp_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variant_index: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minor_loop_index: Option<u32>,
    pub field_mT: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step_mT_before: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step_mT_after: Option<f64>,
    pub detector: String,
    pub action: String,
    pub outcome: String,
    pub metrics: HysteresisSupervisorEventMetrics,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub advisory_payload: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct HysteresisSupervisorLogArtifact {
    pub schema_version: String,
    pub events: Vec<HysteresisSupervisorEvent>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct HysteresisSupervisorSummary {
    pub schema_version: String,
    pub mode: String,
    pub regime: String,
    pub energy_lyapunov_enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub energy_lyapunov_disabled_reason: Option<String>,
    pub thermal_kick_qualified: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thermal_kick_unavailable_reason: Option<String>,
    #[serde(default)]
    pub stability_test_qualified: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stability_test_unavailable_reason: Option<String>,
    pub preflight_symmetry_risk: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub preflight_realism_applied: Vec<String>,
    pub rollbacks: u64,
    pub step_shrinks: u64,
    pub step_grows: u64,
    pub solver_escalations: u64,
    pub saddle_probes: u64,
    pub saddle_escapes: u64,
    /// States whose stability test gave the minimum verdict. Nothing else certifies.
    pub minima_certified: u64,
    #[serde(default)]
    pub stability_tests: u64,
    #[serde(default)]
    pub saddles_detected: u64,
    #[serde(default)]
    pub stability_undetermined: u64,
    pub thermal_kicks: u64,
    pub advisories: u64,
    pub estimated_points_saved: i64,
    pub restarts: u32,
    pub accepted_points: u64,
    pub rejected_candidates: u64,
    pub budget_caps_hit: u64,
    pub ring_buffer_slot_count: u32,
    pub log_path: String,
    pub summary_path: String,
    pub live_sidecar_path: String,
}

impl HysteresisSupervisorSummary {
    pub fn from_plan(planned: &PlannedHysteresisSupervisorIR) -> Self {
        Self {
            schema_version: HYSTERESIS_SUPERVISOR_SUMMARY_SCHEMA_VERSION.to_string(),
            mode: planned.resolved_mode.as_str().to_string(),
            regime: planned.regime.clone(),
            energy_lyapunov_enabled: planned.energy_lyapunov_enabled,
            energy_lyapunov_disabled_reason: planned.energy_lyapunov_disabled_reason.clone(),
            thermal_kick_qualified: planned.thermal_kick_qualified,
            thermal_kick_unavailable_reason: planned.thermal_kick_unavailable_reason.clone(),
            stability_test_qualified: planned.stability_test_qualified,
            stability_test_unavailable_reason: planned.stability_test_unavailable_reason.clone(),
            preflight_symmetry_risk: planned.preflight_symmetry_risk,
            preflight_realism_applied: planned.preflight_realism_applied.clone(),
            rollbacks: 0,
            step_shrinks: 0,
            step_grows: 0,
            solver_escalations: 0,
            saddle_probes: 0,
            saddle_escapes: 0,
            minima_certified: 0,
            stability_tests: 0,
            saddles_detected: 0,
            stability_undetermined: 0,
            thermal_kicks: 0,
            advisories: 0,
            estimated_points_saved: 0,
            restarts: 0,
            accepted_points: 0,
            rejected_candidates: 0,
            budget_caps_hit: 0,
            ring_buffer_slot_count: planned.ring_buffer_slot_count,
            log_path: HYSTERESIS_SUPERVISOR_LOG_FILENAME.to_string(),
            summary_path: HYSTERESIS_SUPERVISOR_SUMMARY_FILENAME.to_string(),
            live_sidecar_path: HYSTERESIS_SUPERVISOR_LIVE_JSONL_FILENAME.to_string(),
        }
    }
}

/// Event recorder persisting live NDJSON lines non-blockingly and finalized JSON artifacts.
pub struct HysteresisSupervisorRecorder {
    pub events: Vec<HysteresisSupervisorEvent>,
    pub summary: HysteresisSupervisorSummary,
    next_seq: u64,
    live_file: Option<File>,
    mirror_file: Option<File>,
    output_dir: PathBuf,
}

impl HysteresisSupervisorRecorder {
    pub fn new(planned: &PlannedHysteresisSupervisorIR, output_dir: &Path) -> Result<Self, RunError> {
        fs::create_dir_all(output_dir).map_err(|error| RunError {
            message: format!(
                "Failed to create hysteresis supervisor artifact directory '{}': {error}",
                output_dir.display()
            ),
        })?;
        let live_path = output_dir.join(HYSTERESIS_SUPERVISOR_LIVE_JSONL_FILENAME);
        let live_file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&live_path)
            .ok();
        let mirror_file = std::env::var_os(HYSTERESIS_SUPERVISOR_LIVE_JSONL_ENV)
            .filter(|val| !val.is_empty())
            .and_then(|val| {
                let path = PathBuf::from(val);
                if let Some(parent) = path.parent() {
                    let _ = fs::create_dir_all(parent);
                }
                OpenOptions::new().create(true).append(true).open(&path).ok()
            });
        Ok(Self {
            events: Vec::new(),
            summary: HysteresisSupervisorSummary::from_plan(planned),
            next_seq: 1,
            live_file,
            mirror_file,
            output_dir: output_dir.to_path_buf(),
        })
    }

    pub fn from_prior_restart(
        mut prior: Self,
        new_planned: &PlannedHysteresisSupervisorIR,
    ) -> Self {
        prior.summary.mode = new_planned.resolved_mode.as_str().to_string();
        prior.summary.regime = new_planned.regime.clone();
        prior.summary.energy_lyapunov_enabled = new_planned.energy_lyapunov_enabled;
        prior.summary.energy_lyapunov_disabled_reason =
            new_planned.energy_lyapunov_disabled_reason.clone();
        prior.summary.thermal_kick_qualified = new_planned.thermal_kick_qualified;
        prior.summary.thermal_kick_unavailable_reason =
            new_planned.thermal_kick_unavailable_reason.clone();
        prior.summary.stability_test_qualified = new_planned.stability_test_qualified;
        prior.summary.stability_test_unavailable_reason =
            new_planned.stability_test_unavailable_reason.clone();
        prior.summary.preflight_symmetry_risk = new_planned.preflight_symmetry_risk;
        for applied in &new_planned.preflight_realism_applied {
            if !prior
                .summary
                .preflight_realism_applied
                .iter()
                .any(|existing| existing == applied)
            {
                prior.summary.preflight_realism_applied.push(applied.clone());
            }
        }
        prior.summary.ring_buffer_slot_count = new_planned.ring_buffer_slot_count;
        prior
    }

    #[allow(clippy::too_many_arguments)]
    pub fn emit(
        &mut self,
        branch_id: Option<&str>,
        variant_index: Option<u32>,
        minor_loop_index: Option<u32>,
        field_mT: f64,
        step_mT_before: Option<f64>,
        step_mT_after: Option<f64>,
        detector: &str,
        action: &str,
        outcome: &str,
        metrics: HysteresisSupervisorEventMetrics,
        message: impl Into<String>,
        advisory_payload: Option<serde_json::Value>,
    ) {
        let seq = self.next_seq;
        self.next_seq += 1;
        let timestamp_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        let event = HysteresisSupervisorEvent {
            schema_version: HYSTERESIS_SUPERVISOR_LOG_SCHEMA_VERSION.to_string(),
            seq,
            timestamp_ms,
            branch_id: branch_id.map(str::to_string),
            variant_index,
            minor_loop_index,
            field_mT,
            step_mT_before,
            step_mT_after,
            detector: detector.to_string(),
            action: action.to_string(),
            outcome: outcome.to_string(),
            metrics,
            message: message.into(),
            advisory_payload,
        };
        if let Ok(line) = serde_json::to_string(&event) {
            if let Some(file) = self.live_file.as_mut() {
                let _ = writeln!(file, "{line}");
                let _ = file.flush();
            }
            if let Some(file) = self.mirror_file.as_mut() {
                let _ = writeln!(file, "{line}");
                let _ = file.flush();
            }
        }
        self.events.push(event);
    }

    pub fn emit_preflight_events(
        &mut self,
        planned: &PlannedHysteresisSupervisorIR,
        initial_field_mT: f64,
    ) {
        if !planned.preflight_realism_applied.is_empty() {
            self.emit(
                None,
                None,
                None,
                initial_field_mT,
                None,
                None,
                "preflight",
                "preflight_realism",
                "applied",
                HysteresisSupervisorEventMetrics::default(),
                format!(
                    "Applied preflight model realism before point 0: {}",
                    planned.preflight_realism_applied.join(", ")
                ),
                None,
            );
        }

        if let Some(reason) = planned.energy_lyapunov_disabled_reason.as_deref() {
            self.emit(
                None,
                None,
                None,
                initial_field_mT,
                None,
                None,
                "preflight",
                "observe",
                "applied",
                HysteresisSupervisorEventMetrics::default(),
                format!("Lyapunov energy monotonicity disabled: {reason}"),
                None,
            );
        }

        if let Some(reason) = planned.thermal_kick_unavailable_reason.as_deref() {
            if !planned.thermal_kick_qualified {
                self.emit(
                    None,
                    None,
                    None,
                    initial_field_mT,
                    None,
                    None,
                    "preflight",
                    "observe",
                    "applied",
                    HysteresisSupervisorEventMetrics::default(),
                    format!("Thermal kick Stage B unavailable on resolved lane: {reason}"),
                    None,
                );
            }
        }

        for advisory in &planned.preflight_advisories {
            let payload = if planned.preflight_symmetry_risk {
                Some(build_realism_advisory_payload(
                    planned,
                    vec![advisory.clone()],
                ))
            } else {
                None
            };
            self.summary.advisories += 1;
            self.emit(
                None,
                None,
                None,
                initial_field_mT,
                None,
                None,
                "preflight",
                "advise",
                "advisory",
                HysteresisSupervisorEventMetrics::default(),
                advisory.clone(),
                payload,
            );
        }
    }

    pub fn flush_artifacts(&self) -> Result<(), RunError> {
        let log_artifact = HysteresisSupervisorLogArtifact {
            schema_version: HYSTERESIS_SUPERVISOR_LOG_SCHEMA_VERSION.to_string(),
            events: self.events.clone(),
        };
        let log_json = serde_json::to_string_pretty(&log_artifact).map_err(|error| RunError {
            message: format!("Failed to serialize hysteresis supervisor log: {error}"),
        })?;
        fs::write(
            self.output_dir.join(HYSTERESIS_SUPERVISOR_LOG_FILENAME),
            log_json,
        )
        .map_err(|error| RunError {
            message: format!("Failed to write hysteresis supervisor log: {error}"),
        })?;

        let summary_json =
            serde_json::to_string_pretty(&self.summary).map_err(|error| RunError {
                message: format!("Failed to serialize hysteresis supervisor summary: {error}"),
            })?;
        fs::write(
            self.output_dir.join(HYSTERESIS_SUPERVISOR_SUMMARY_FILENAME),
            summary_json,
        )
        .map_err(|error| RunError {
            message: format!("Failed to write hysteresis supervisor summary: {error}"),
        })?;
        Ok(())
    }
}

pub fn build_realism_advisory_payload(
    planned: &PlannedHysteresisSupervisorIR,
    reasons: Vec<String>,
) -> serde_json::Value {
    let recommended_tool = if planned.grains_policy != ModelRealismPolicyIR::Off {
        "voronoi_grains"
    } else if planned.nucleation_spot_policy != ModelRealismPolicyIR::Off {
        "nucleation_spot"
    } else {
        "bias_field_mT"
    };
    let mut obj = serde_json::Map::new();
    obj.insert(
        "kind".to_string(),
        serde_json::Value::String("realism_comparison".to_string()),
    );
    obj.insert(
        "recommended_tool".to_string(),
        serde_json::Value::String(recommended_tool.to_string()),
    );
    if let Some(grains) = planned.grains_preset.as_ref() {
        if let Ok(val) = serde_json::to_value(grains) {
            obj.insert("grains_preset".to_string(), val);
        }
    }
    if let Some(spot) = planned.nucleation_spot.as_ref() {
        if let Ok(val) = serde_json::to_value(spot) {
            obj.insert("nucleation_spot".to_string(), val);
        }
    }
    obj.insert(
        "reasons".to_string(),
        serde_json::Value::Array(reasons.into_iter().map(serde_json::Value::String).collect()),
    );
    serde_json::Value::Object(obj)
}

pub fn build_tool_advisory_payload(
    recommended_tool: &str,
    reasons: Vec<String>,
) -> serde_json::Value {
    serde_json::json!({
        "kind": "realism_comparison",
        "recommended_tool": recommended_tool,
        "reasons": reasons,
    })
}

pub fn restart_auto_allowed_by_environment() -> bool {
    std::env::var(HYSTERESIS_SUPERVISOR_DISABLE_RESTART_AUTO_ENV)
        .map(|v| {
            let trimmed = v.trim();
            !(trimmed == "1"
                || trimmed.eq_ignore_ascii_case("true")
                || trimmed.eq_ignore_ascii_case("yes"))
        })
        .unwrap_or(true)
}

// ---------------------------------------------------------------------------
// Pre-Allocated Zero-Allocation Host Ring Buffer & Logical Slot Tracker
// ---------------------------------------------------------------------------

/// Pre-allocated host ring buffer for FDM CPU (or non-persistent fallback) paths.
/// All slot vectors are allocated ONCE at session setup; save/restore perform pure memcpy.
#[derive(Debug, Clone)]
pub struct CpuHostRingBuffer {
    slots: Vec<Vec<[f64; 3]>>,
    occupied: Vec<bool>,
    spin_count: usize,
}

impl CpuHostRingBuffer {
    pub fn new(slot_count: u32, spin_count: usize) -> Result<Self, RunError> {
        if slot_count > HYSTERESIS_SUPERVISOR_MAX_RING_SLOTS {
            return Err(RunError {
                message: format!(
                    "Hysteresis supervisor ring buffer slot_count={slot_count} exceeds max {}",
                    HYSTERESIS_SUPERVISOR_MAX_RING_SLOTS
                ),
            });
        }
        let n_slots = slot_count as usize;
        let mut slots = Vec::with_capacity(n_slots);
        for _ in 0..n_slots {
            slots.push(vec![[0.0; 3]; spin_count]);
        }
        Ok(Self {
            slots,
            occupied: vec![false; n_slots],
            spin_count,
        })
    }

    pub fn slot_count(&self) -> u32 {
        self.slots.len() as u32
    }

    pub fn spin_count(&self) -> usize {
        self.spin_count
    }

    pub fn save_slot(&mut self, slot: u32, src: &[[f64; 3]]) -> Result<(), RunError> {
        let idx = slot as usize;
        if idx >= self.slots.len() {
            return Err(RunError {
                message: format!(
                    "CPU ring buffer save_slot({slot}) out of range (slot_count={})",
                    self.slots.len()
                ),
            });
        }
        if src.len() != self.spin_count {
            return Err(RunError {
                message: format!(
                    "CPU ring buffer save_slot({slot}) spin count mismatch: expected {}, got {}",
                    self.spin_count,
                    src.len()
                ),
            });
        }
        self.slots[idx].copy_from_slice(src);
        self.occupied[idx] = true;
        Ok(())
    }

    pub fn restore_slot(&self, slot: u32, dst: &mut [[f64; 3]]) -> Result<(), RunError> {
        let idx = slot as usize;
        if idx >= self.slots.len() {
            return Err(RunError {
                message: format!(
                    "CPU ring buffer restore_slot({slot}) out of range (slot_count={})",
                    self.slots.len()
                ),
            });
        }
        if !self.occupied[idx] {
            return Err(RunError {
                message: format!("CPU ring buffer restore_slot({slot}) called on empty slot"),
            });
        }
        if dst.len() != self.spin_count {
            return Err(RunError {
                message: format!(
                    "CPU ring buffer restore_slot({slot}) spin count mismatch: expected {}, got {}",
                    self.spin_count,
                    dst.len()
                ),
            });
        }
        dst.copy_from_slice(&self.slots[idx]);
        Ok(())
    }
}

/// Logical history ring tracker mapping accepted branch points to slots `0..rollback_depth`
/// and reserving slot `rollback_depth` exclusively as the probe scratch slot `m_base`.
#[derive(Debug, Clone)]
pub struct SupervisorRingHistory<T> {
    rollback_depth: u32,
    entries: VecDeque<(u32, T)>,
}

impl<T> SupervisorRingHistory<T> {
    pub fn new(rollback_depth: u32) -> Self {
        let depth = rollback_depth.clamp(1, HYSTERESIS_SUPERVISOR_MAX_RING_SLOTS - 1);
        Self {
            rollback_depth: depth,
            entries: VecDeque::with_capacity(depth as usize),
        }
    }

    pub fn probe_scratch_slot(&self) -> u32 {
        self.rollback_depth
    }

    pub fn rollback_depth(&self) -> u32 {
        self.rollback_depth
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }

    /// Return the physical slot index to write the next accepted state into.
    pub fn next_save_slot(&self) -> u32 {
        match self.entries.back() {
            Some((last_slot, _)) => (*last_slot + 1) % self.rollback_depth,
            None => 0,
        }
    }

    /// Commit metadata for the state saved into `slot`.
    pub fn push_saved(&mut self, slot: u32, meta: T) {
        if self.entries.len() == self.rollback_depth as usize {
            self.entries.pop_front();
        }
        self.entries.push_back((slot, meta));
    }

    /// Latest accepted `(slot, &meta)` (`m_{i-1}`).
    pub fn latest(&self) -> Option<(u32, &T)> {
        self.entries.back().map(|(s, m)| (*s, m))
    }

    /// Second-latest accepted `(slot, &meta)` (`m_{i-2}`), if available.
    pub fn second_latest(&self) -> Option<(u32, &T)> {
        if self.entries.len() >= 2 {
            self.entries
                .get(self.entries.len() - 2)
                .map(|(s, m)| (*s, m))
        } else {
            None
        }
    }

    /// Pop the latest accepted entry (used during a 2-point rollback).
    pub fn pop_latest(&mut self) -> Option<(u32, T)> {
        self.entries.pop_back()
    }

    /// Count consecutive trailing entries matching `predicate` from the latest entry backwards.
    pub fn trailing_count(&self, predicate: impl Fn(&T) -> bool) -> u32 {
        self.entries
            .iter()
            .rev()
            .take_while(|(_, meta)| predicate(meta))
            .count() as u32
    }
}

// ---------------------------------------------------------------------------
// Bit-Identical Philox-4x32-10 + Low-k Periodic Mode Perturbation (Board #10)
// ---------------------------------------------------------------------------

const PHILOX_M0: u32 = 0xD251_1F53;
const PHILOX_M1: u32 = 0xCD9E_8D57;
const PHILOX_W0: u32 = 0x9E37_79B9;
const PHILOX_W1: u32 = 0xBB67_AE85;
const PHILOX_TAG_CELL: u32 = 0x5355_5052; // "SUPR"
const PHILOX_TAG_MODE: u32 = 0x4D4F_4445; // "MODE"
const INV_U32_RANGE_2: f64 = 2.0 / 4_294_967_296.0;
const TWO_PI_OVER_U32_RANGE: f64 = (2.0 * std::f64::consts::PI) / 4_294_967_296.0;

/// Exact Philox-4x32-10 matching `native-gpu` CUDA/C++ kernels bit-for-bit.
#[inline]
pub fn philox4x32_10(mut c: [u32; 4], mut key: [u32; 2]) -> [u32; 4] {
    for r in 0..10 {
        let p0 = (PHILOX_M0 as u64).wrapping_mul(c[0] as u64);
        let p1 = (PHILOX_M1 as u64).wrapping_mul(c[2] as u64);
        let next_c0 = ((p1 >> 32) as u32) ^ c[1] ^ key[0];
        let next_c1 = p1 as u32;
        let next_c2 = ((p0 >> 32) as u32) ^ c[3] ^ key[1];
        let next_c3 = p0 as u32;
        c = [next_c0, next_c1, next_c2, next_c3];
        if r < 9 {
            key[0] = key[0].wrapping_add(PHILOX_W0);
            key[1] = key[1].wrapping_add(PHILOX_W1);
        }
    }
    c
}

#[inline]
fn apply_transverse_perturbation_spin(
    m: [f64; 3],
    angle_rad: f64,
    eta1: f64,
    eta2: f64,
) -> [f64; 3] {
    let norm = (m[0] * m[0] + m[1] * m[1] + m[2] * m[2]).sqrt();
    if !norm.is_finite() || norm <= 0.0 {
        return m;
    }
    let inv_norm = 1.0 / norm;
    let mx = m[0] * inv_norm;
    let my = m[1] * inv_norm;
    let mz = m[2] * inv_norm;

    let (e1x, e1y, e1z) = if mz.abs() < 0.9 {
        let len = (my * my + mx * mx).sqrt();
        if len > 0.0 {
            (-my / len, mx / len, 0.0)
        } else {
            (1.0, 0.0, 0.0)
        }
    } else {
        let len = (mz * mz + my * my).sqrt();
        if len > 0.0 {
            (0.0, -mz / len, my / len)
        } else {
            (0.0, 1.0, 0.0)
        }
    };
    let e2x = my * e1z - mz * e1y;
    let e2y = mz * e1x - mx * e1z;
    let e2z = mx * e1y - my * e1x;

    let px = mx + angle_rad * (eta1 * e1x + eta2 * e2x);
    let py = my + angle_rad * (eta1 * e1y + eta2 * e2y);
    let pz = mz + angle_rad * (eta1 * e1z + eta2 * e2z);
    let pnorm = (px * px + py * py + pz * pz).sqrt();
    if !pnorm.is_finite() || pnorm <= 0.0 {
        [mx, my, mz]
    } else {
        let inv_p = 1.0 / pnorm;
        [px * inv_p, py * inv_p, pz * inv_p]
    }
}

/// Rayon-parallel Philox-4x32-10 + low-k PBC periodic mode perturbation for one 3D FDM grid slice.
/// Strictly skips inactive cells, frozen spins, zero/non-positive `Ms`, and zero-norm spins.
#[allow(clippy::too_many_arguments)]
pub fn perturb_grid_slice_rayon(
    m: &mut [[f64; 3]],
    dims: [u32; 3],
    active_mask: Option<&[bool]>,
    frozen_mask: Option<&[bool]>,
    ms_field: Option<&[f64]>,
    base_ms: f64,
    angle_rad: f64,
    mode_flags: u32,
    seed: u64,
    stream_tag: u32,
) {
    let want_rand = (mode_flags & HYSTERESIS_SUPERVISOR_PERTURB_RANDOM_TRANSVERSE) != 0;
    let want_mode = (mode_flags & HYSTERESIS_SUPERVISOR_PERTURB_LOW_K_PERIODIC) != 0;
    if (!want_rand && !want_mode) || !angle_rad.is_finite() || angle_rad <= 0.0 {
        return;
    }

    let nx = dims[0].max(1) as usize;
    let ny = dims[1].max(1) as usize;
    let nz = dims[2].max(1) as usize;
    let key = [seed as u32, (seed >> 32) as u32];

    let (phi_x, phi_y, phi_z) = if want_mode {
        let draws = philox4x32_10(
            [0xFFFF_FFFF, 0xFFFF_FFFF, stream_tag, PHILOX_TAG_MODE],
            key,
        );
        (
            (draws[0] as f64 + 0.5) * TWO_PI_OVER_U32_RANGE,
            (draws[1] as f64 + 0.5) * TWO_PI_OVER_U32_RANGE,
            (draws[2] as f64 + 0.5) * TWO_PI_OVER_U32_RANGE,
        )
    } else {
        (0.0, 0.0, 0.0)
    };
    let use_x = nx > 1;
    let use_y = ny > 1;
    let use_z = !use_x && !use_y && nz > 1;
    let active_axes = (use_x as u32) + (use_y as u32) + (use_z as u32);
    let mode_norm = if active_axes > 0 {
        1.0 / (active_axes as f64).sqrt()
    } else {
        0.0
    };
    let two_pi = 2.0 * std::f64::consts::PI;

    m.par_iter_mut().enumerate().for_each(|(idx, spin)| {
        if active_mask.is_some_and(|mask| !mask.get(idx).copied().unwrap_or(true)) {
            return;
        }
        if frozen_mask.is_some_and(|mask| mask.get(idx).copied().unwrap_or(false)) {
            return;
        }
        let ms = ms_field
            .and_then(|field| field.get(idx).copied())
            .unwrap_or(base_ms);
        if !ms.is_finite() || ms <= 0.0 {
            return;
        }
        if spin[0] * spin[0] + spin[1] * spin[1] + spin[2] * spin[2] <= 0.0 {
            return;
        }

        let (rand1, rand2) = if want_rand {
            let idx64 = idx as u64;
            let draws = philox4x32_10(
                [idx64 as u32, (idx64 >> 32) as u32, stream_tag, PHILOX_TAG_CELL],
                key,
            );
            (
                (draws[0] as f64 + 0.5) * INV_U32_RANGE_2 - 1.0,
                (draws[1] as f64 + 0.5) * INV_U32_RANGE_2 - 1.0,
            )
        } else {
            (0.0, 0.0)
        };

        let (mode1, mode2) = if want_mode && active_axes > 0 {
            let ix = idx % nx;
            let iy = (idx / nx) % ny;
            let iz = idx / (nx * ny);
            let mut m1 = 0.0_f64;
            let mut m2 = 0.0_f64;
            if use_x {
                let fx = (ix as f64 + 0.5) / (nx as f64);
                let arg = two_pi * fx + phi_x;
                m1 += arg.cos();
                m2 += arg.sin();
            }
            if use_y {
                let fy = (iy as f64 + 0.5) / (ny as f64);
                let arg = two_pi * fy + phi_y;
                m1 += arg.cos();
                m2 += arg.sin();
            }
            if use_z {
                let fz = (iz as f64 + 0.5) / (nz as f64);
                let arg = two_pi * fz + phi_z;
                m1 += arg.cos();
                m2 += arg.sin();
            }
            let k0_1 = if phi_z < std::f64::consts::PI {
                1.0
            } else {
                -1.0
            };
            let k0_2 = phi_z.sin();
            (
                0.6 * k0_1 + 0.4 * (m1 * mode_norm),
                0.6 * k0_2 + 0.4 * (m2 * mode_norm),
            )
        } else if want_mode {
            let k0_1 = if phi_z < std::f64::consts::PI {
                1.0
            } else {
                -1.0
            };
            (0.6 * k0_1, 0.6 * phi_z.sin())
        } else {
            (0.0, 0.0)
        };

        let (eta1, eta2) = match (want_rand, want_mode) {
            (true, true) => (0.5 * rand1 + 0.5 * mode1, 0.5 * rand2 + 0.5 * mode2),
            (true, false) => (rand1, rand2),
            (false, true) => (mode1, mode2),
            (false, false) => (0.0, 0.0),
        };

        *spin = apply_transverse_perturbation_spin(*spin, angle_rad, eta1, eta2);
    });
}

/// Rayon-parallel Philox-4x32-10 + vertex-coordinate low-k mode perturbation for FEM CPU fallback.
#[allow(clippy::too_many_arguments)]
pub fn perturb_fem_nodes_rayon(
    m: &mut [[f64; 3]],
    nodes: &[[f64; 3]],
    frozen_mask: Option<&[bool]>,
    ms_field: Option<&[f64]>,
    base_ms: f64,
    angle_rad: f64,
    mode_flags: u32,
    seed: u64,
) {
    let want_rand = (mode_flags & HYSTERESIS_SUPERVISOR_PERTURB_RANDOM_TRANSVERSE) != 0;
    let want_mode = (mode_flags & HYSTERESIS_SUPERVISOR_PERTURB_LOW_K_PERIODIC) != 0;
    if (!want_rand && !want_mode) || !angle_rad.is_finite() || angle_rad <= 0.0 {
        return;
    }

    let key = [seed as u32, (seed >> 32) as u32];
    let (phi_x, phi_y, phi_z) = if want_mode {
        let draws = philox4x32_10([0xFFFF_FFFF, 0xFFFF_FFFF, 0, PHILOX_TAG_MODE], key);
        (
            (draws[0] as f64 + 0.5) * TWO_PI_OVER_U32_RANGE,
            (draws[1] as f64 + 0.5) * TWO_PI_OVER_U32_RANGE,
            (draws[2] as f64 + 0.5) * TWO_PI_OVER_U32_RANGE,
        )
    } else {
        (0.0, 0.0, 0.0)
    };

    let (mut min_c, mut max_c) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
    for pt in nodes.iter().take(m.len()) {
        for ax in 0..3 {
            min_c[ax] = min_c[ax].min(pt[ax]);
            max_c[ax] = max_c[ax].max(pt[ax]);
        }
    }
    let span = [
        (max_c[0] - min_c[0]).max(0.0),
        (max_c[1] - min_c[1]).max(0.0),
        (max_c[2] - min_c[2]).max(0.0),
    ];
    let use_x = span[0] > 1.0e-18;
    let use_y = span[1] > 1.0e-18;
    let use_z = !use_x && !use_y && span[2] > 1.0e-18;
    let active_axes = (use_x as u32) + (use_y as u32) + (use_z as u32);
    let mode_norm = if active_axes > 0 {
        1.0 / (active_axes as f64).sqrt()
    } else {
        0.0
    };
    let two_pi = 2.0 * std::f64::consts::PI;

    m.par_iter_mut().enumerate().for_each(|(idx, spin)| {
        if frozen_mask.is_some_and(|mask| mask.get(idx).copied().unwrap_or(false)) {
            return;
        }
        let ms = ms_field
            .and_then(|field| field.get(idx).copied())
            .unwrap_or(base_ms);
        if !ms.is_finite() || ms <= 0.0 {
            return;
        }
        if spin[0] * spin[0] + spin[1] * spin[1] + spin[2] * spin[2] <= 0.0 {
            return;
        }

        let (rand1, rand2) = if want_rand {
            let idx64 = idx as u64;
            let draws = philox4x32_10(
                [idx64 as u32, (idx64 >> 32) as u32, 0, PHILOX_TAG_CELL],
                key,
            );
            (
                (draws[0] as f64 + 0.5) * INV_U32_RANGE_2 - 1.0,
                (draws[1] as f64 + 0.5) * INV_U32_RANGE_2 - 1.0,
            )
        } else {
            (0.0, 0.0)
        };

        let (mode1, mode2) = if want_mode {
            if let Some(pt) = nodes.get(idx) {
                let mut m1 = 0.0_f64;
                let mut m2 = 0.0_f64;
                if active_axes > 0 {
                    if use_x {
                        let fx = (pt[0] - min_c[0]) / span[0];
                        let arg = two_pi * fx + phi_x;
                        m1 += arg.cos();
                        m2 += arg.sin();
                    }
                    if use_y {
                        let fy = (pt[1] - min_c[1]) / span[1];
                        let arg = two_pi * fy + phi_y;
                        m1 += arg.cos();
                        m2 += arg.sin();
                    }
                    if use_z {
                        let fz = (pt[2] - min_c[2]) / span[2];
                        let arg = two_pi * fz + phi_z;
                        m1 += arg.cos();
                        m2 += arg.sin();
                    }
                }
                let k0_1 = if phi_z < std::f64::consts::PI {
                    1.0
                } else {
                    -1.0
                };
                let k0_2 = phi_z.sin();
                (
                    0.6 * k0_1 + 0.4 * (m1 * mode_norm),
                    0.6 * k0_2 + 0.4 * (m2 * mode_norm),
                )
            } else {
                (0.0, 0.0)
            }
        } else {
            (0.0, 0.0)
        };

        let (eta1, eta2) = match (want_rand, want_mode) {
            (true, true) => (0.5 * rand1 + 0.5 * mode1, 0.5 * rand2 + 0.5 * mode2),
            (true, false) => (rand1, rand2),
            (false, true) => (mode1, mode2),
            (false, false) => (0.0, 0.0),
        };

        *spin = apply_transverse_perturbation_spin(*spin, angle_rad, eta1, eta2);
    });
}

/// Dispatch CPU host magnetization perturbation matching the active backend plan.
pub fn perturb_backend_cpu_magnetization_rayon(
    backend_plan: &BackendPlanIR,
    m: &mut [[f64; 3]],
    angle_rad: f64,
    mode_flags: u32,
    seed: u64,
) -> Result<(), RunError> {
    match backend_plan {
        BackendPlanIR::Fdm(fdm) => {
            perturb_grid_slice_rayon(
                m,
                fdm.grid.cells,
                fdm.active_mask.as_deref(),
                fdm.frozen_spins.as_ref().map(|f| f.frozen_mask.as_slice()),
                fdm.material.ms_field.as_deref(),
                fdm.material.saturation_magnetisation,
                angle_rad,
                mode_flags,
                seed,
                0,
            );
            Ok(())
        }
        BackendPlanIR::FdmMultilayer(ml) => {
            let full_frozen = ml.frozen_spins.as_ref().map(|f| f.frozen_mask.as_slice());
            let mut offset = 0usize;
            for (layer_idx, layer) in ml.layers.iter().enumerate() {
                let count = layer.initial_magnetization.len();
                let end = offset.checked_add(count).ok_or_else(|| RunError {
                    message: "Multilayer CPU perturbation offset overflow".to_string(),
                })?;
                let m_len = m.len();
                let slice = m.get_mut(offset..end).ok_or_else(|| RunError {
                    message: format!(
                        "Multilayer CPU perturbation length mismatch: expected at least {end}, got {m_len}"
                    ),
                })?;
                let layer_frozen = full_frozen.and_then(|mask| mask.get(offset..end));
                perturb_grid_slice_rayon(
                    slice,
                    layer.native_grid,
                    layer.native_active_mask.as_deref(),
                    layer_frozen,
                    layer.material.ms_field.as_deref(),
                    layer.material.saturation_magnetisation,
                    angle_rad,
                    mode_flags,
                    seed,
                    layer_idx as u32,
                );
                offset = end;
            }
            Ok(())
        }
        BackendPlanIR::Fem(fem) => {
            perturb_fem_nodes_rayon(
                m,
                &fem.mesh.nodes,
                fem.frozen_spins.as_ref().map(|f| f.frozen_mask.as_slice()),
                fem.material.ms_field.as_deref(),
                fem.material.saturation_magnetisation,
                angle_rad,
                mode_flags,
                seed,
            );
            Ok(())
        }
        _ => Err(RunError {
            message: "Unsupported backend plan for CPU supervisor perturbation".to_string(),
        }),
    }
}

// ---------------------------------------------------------------------------
// Energy Accounting, O(1) Zeeman Shift & Metric Helpers
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PointEnergySnapshot {
    pub field_mT: f64,
    pub h_ext_apm: [f64; 3],
    pub m_avg: [f64; 3],
    pub m_parallel: f64,
    pub e_ex_j: f64,
    pub e_demag_j: f64,
    pub e_ani_j: f64,
    pub e_dmi_j: f64,
    pub e_zeeman_j: f64,
    pub e_tot_j: f64,
    pub max_torque_apm: f64,
}

impl PointEnergySnapshot {
    pub fn from_step_stats(
        field_mT: f64,
        h_ext_apm: [f64; 3],
        m_avg: [f64; 3],
        m_parallel: f64,
        stats: &StepStats,
    ) -> Self {
        Self {
            field_mT,
            h_ext_apm,
            m_avg,
            m_parallel,
            e_ex_j: stats.e_ex,
            e_demag_j: stats.e_demag,
            e_ani_j: stats.e_ani,
            e_dmi_j: stats.e_dmi,
            e_zeeman_j: stats.e_ext,
            e_tot_j: stats.e_total,
            max_torque_apm: stats.max_torque_Apm,
        }
    }

    #[inline]
    pub fn e_struct_j(&self) -> f64 {
        self.e_ex_j + self.e_demag_j + self.e_ani_j + self.e_dmi_j
    }

    #[inline]
    pub fn energies_finite(&self) -> bool {
        self.e_tot_j.is_finite()
            && self.e_ex_j.is_finite()
            && self.e_demag_j.is_finite()
            && self.e_ani_j.is_finite()
            && self.e_dmi_j.is_finite()
            && self.e_zeeman_j.is_finite()
    }
}

/// Compute total magnetic moment `M_tot = integral_{Omega_mag} Ms(r) dV` [A*m^2].
pub fn total_magnetic_moment_am2(
    backend_plan: &BackendPlanIR,
    averaging_weights: Option<&[f64]>,
) -> f64 {
    match backend_plan {
        BackendPlanIR::Fdm(fdm) => {
            let cell_vol = fdm.cell_size[0] * fdm.cell_size[1] * fdm.cell_size[2];
            if !cell_vol.is_finite() || cell_vol <= 0.0 {
                return 0.0;
            }
            if let Some(weights) = averaging_weights {
                // Single-grid FDM averaging weights store `Ms * phi` (without cell volume).
                let sum_ms_phi: f64 = weights
                    .iter()
                    .copied()
                    .filter(|w| w.is_finite() && *w > 0.0)
                    .sum();
                sum_ms_phi * cell_vol
            } else {
                let active_cells = fdm
                    .active_mask
                    .as_ref()
                    .map(|mask| mask.iter().filter(|a| **a).count())
                    .unwrap_or(fdm.initial_magnetization.len());
                fdm.material.saturation_magnetisation.max(0.0) * (active_cells as f64) * cell_vol
            }
        }
        BackendPlanIR::FdmMultilayer(ml) => {
            if let Some(weights) = averaging_weights {
                // Multilayer averaging weights already store `Ms * cell_volume` [A*m^2].
                weights
                    .iter()
                    .copied()
                    .filter(|w| w.is_finite() && *w > 0.0)
                    .sum()
            } else {
                ml.layers
                    .iter()
                    .map(|layer| {
                        let cell_vol = layer.native_cell_size[0]
                            * layer.native_cell_size[1]
                            * layer.native_cell_size[2];
                        let active = layer
                            .native_active_mask
                            .as_ref()
                            .map(|m| m.iter().filter(|a| **a).count())
                            .unwrap_or(layer.initial_magnetization.len());
                        layer.material.saturation_magnetisation.max(0.0)
                            * (active as f64)
                            * cell_vol.max(0.0)
                    })
                    .sum()
            }
        }
        BackendPlanIR::Fem(_) => {
            if let Some(weights) = averaging_weights {
                // FEM averaging weights already store `Ms * nodal_volume` [A*m^2].
                weights
                    .iter()
                    .copied()
                    .filter(|w| w.is_finite() && *w > 0.0)
                    .sum()
            } else {
                0.0
            }
        }
        _ => 0.0,
    }
}

/// Exact O(1) Zeeman energy shift:
/// `E_tot(m_{i-1}; H_cand) = E_tot(m_{i-1}; H_{i-1}) - mu_0 * M_tot * <m>_{i-1} . (H_cand - H_{i-1})`.
#[inline]
pub fn zeeman_shifted_energy_j(
    prev: &PointEnergySnapshot,
    h_cand_apm: [f64; 3],
    total_moment_am2: f64,
) -> f64 {
    let dh = [
        h_cand_apm[0] - prev.h_ext_apm[0],
        h_cand_apm[1] - prev.h_ext_apm[1],
        h_cand_apm[2] - prev.h_ext_apm[2],
    ];
    let m_dot_dh = prev.m_avg[0] * dh[0] + prev.m_avg[1] * dh[1] + prev.m_avg[2] * dh[2];
    prev.e_tot_j - MU0 * total_moment_am2 * m_dot_dh
}

/// Positive characteristic energy scale `E_scale` [J]:
/// `max(|E_struct_{i-1}|, |E_tot_{i-1}|, M_tot * 1 mT, 1e-24 J)`.
#[inline]
pub fn characteristic_energy_scale_j(prev: &PointEnergySnapshot, total_moment_am2: f64) -> f64 {
    // M_tot [A*m^2] * 1e-3 [T = J/(A*m^2)] = Zeeman energy at 1 mT [J].
    let ref_1mt_j = total_moment_am2.abs() * 1.0e-3;
    prev.e_struct_j()
        .abs()
        .max(prev.e_tot_j.abs())
        .max(ref_1mt_j)
        .max(1.0e-24)
}

#[inline]
pub fn vector_diff_norm(a: [f64; 3], b: [f64; 3]) -> f64 {
    let dx = a[0] - b[0];
    let dy = a[1] - b[1];
    let dz = a[2] - b[2];
    (dx * dx + dy * dy + dz * dz).sqrt()
}

#[inline]
pub fn vector_angle_deg(a: [f64; 3], b: [f64; 3]) -> f64 {
    let na = (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt();
    let nb = (b[0] * b[0] + b[1] * b[1] + b[2] * b[2]).sqrt();
    if !na.is_finite() || !nb.is_finite() || na <= 1.0e-12 || nb <= 1.0e-12 {
        return 0.0;
    }
    let cos_theta = ((a[0] * b[0] + a[1] * b[1] + a[2] * b[2]) / (na * nb)).clamp(-1.0, 1.0);
    cos_theta.acos().to_degrees()
}

pub fn build_event_metrics(
    cand: &PointEnergySnapshot,
    prev: Option<&PointEnergySnapshot>,
    total_moment_am2: f64,
) -> HysteresisSupervisorEventMetrics {
    let mut metrics = HysteresisSupervisorEventMetrics {
        e_ex_j: Some(cand.e_ex_j),
        e_demag_j: Some(cand.e_demag_j),
        e_ani_j: Some(cand.e_ani_j),
        e_dmi_j: Some(cand.e_dmi_j),
        e_zeeman_j: Some(cand.e_zeeman_j),
        e_tot_j: Some(cand.e_tot_j),
        max_torque: Some(cand.max_torque_apm),
        ..HysteresisSupervisorEventMetrics::default()
    };
    if let Some(prev) = prev {
        let e_scale = characteristic_energy_scale_j(prev, total_moment_am2);
        metrics.dm = Some(vector_diff_norm(cand.m_avg, prev.m_avg));
        metrics.angle_deg = Some(vector_angle_deg(cand.m_avg, prev.m_avg));
        metrics.delta_e_tot_j = Some(cand.e_tot_j - prev.e_tot_j);
        metrics.delta_e_ex_j = Some(cand.e_ex_j - prev.e_ex_j);
        metrics.delta_e_demag_j = Some(cand.e_demag_j - prev.e_demag_j);
        metrics.delta_e_ani_j = Some(cand.e_ani_j - prev.e_ani_j);
        metrics.delta_e_dmi_j = Some(cand.e_dmi_j - prev.e_dmi_j);
        metrics.delta_e_zeeman_j = Some(cand.e_zeeman_j - prev.e_zeeman_j);
        metrics.delta_e_struct_rel = Some((cand.e_struct_j() - prev.e_struct_j()).abs() / e_scale);
    }
    metrics
}

// ---------------------------------------------------------------------------
// Deterministic 5-Detector Evaluation Helpers
// ---------------------------------------------------------------------------

/// Detector 1: Energy Monotonicity Guard (T=0 conservative only).
/// Returns `Some((e_prev_at_cand, excess_j))` if candidate energy rose above tolerance.
pub fn check_energy_monotonicity_violation(
    prev: &PointEnergySnapshot,
    cand: &PointEnergySnapshot,
    total_moment_am2: f64,
) -> Option<(f64, f64)> {
    if !prev.energies_finite() || !cand.energies_finite() {
        return None;
    }
    let e_prev_at_cand = zeeman_shifted_energy_j(prev, cand.h_ext_apm, total_moment_am2);
    let e_scale = characteristic_energy_scale_j(prev, total_moment_am2);
    let tol = ENERGY_MONOTONICITY_REL_TOL * e_scale;
    if cand.e_tot_j > e_prev_at_cand + tol {
        Some((e_prev_at_cand, cand.e_tot_j - e_prev_at_cand))
    } else {
        None
    }
}

/// Detector 3: Overshoot & Switching Jump Detector.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OvershootCheckResult {
    pub triggered: bool,
    pub dm: f64,
    pub angle_deg: f64,
    pub delta_e_struct_rel: f64,
}

pub fn check_overshoot_jump(
    prev: &PointEnergySnapshot,
    cand: &PointEnergySnapshot,
    adaptive: &AdaptiveFieldStepIR,
    total_moment_am2: f64,
    check_structural_energy: bool,
) -> OvershootCheckResult {
    let dm = vector_diff_norm(cand.m_avg, prev.m_avg);
    let angle_deg = vector_angle_deg(cand.m_avg, prev.m_avg);
    let e_scale = characteristic_energy_scale_j(prev, total_moment_am2);
    let delta_e_struct_rel = if prev.energies_finite() && cand.energies_finite() {
        (cand.e_struct_j() - prev.e_struct_j()).abs() / e_scale
    } else {
        0.0
    };
    let triggered = dm > adaptive.max_dm
        || angle_deg > adaptive.max_angle_deg
        || (check_structural_energy && delta_e_struct_rel > adaptive.max_structural_energy_jump_rel);
    OvershootCheckResult {
        triggered,
        dm,
        angle_deg,
        delta_e_struct_rel,
    }
}

/// Detector 4: Anti-aligned metastable lock-in condition (T=0 conservative only).
pub fn is_anti_aligned_saddle_locked(
    cand: &PointEnergySnapshot,
    branch_direction: f64,
    u_H: [f64; 3],
    min_probe_field_mT: f64,
    torque_tol_apm: Option<f64>,
    cand_converged: bool,
) -> bool {
    // Sweeping into opposing polarity: branch_direction * field_mT > 0.0
    if branch_direction * cand.field_mT <= 0.0 || cand.field_mT.abs() < min_probe_field_mT {
        return false;
    }
    let sign = if cand.field_mT >= 0.0 { 1.0 } else { -1.0 };
    let h_hat = [sign * u_H[0], sign * u_H[1], sign * u_H[2]];
    let m_dot_h =
        cand.m_avg[0] * h_hat[0] + cand.m_avg[1] * h_hat[1] + cand.m_avg[2] * h_hat[2];
    let m_norm =
        (cand.m_avg[0] * cand.m_avg[0] + cand.m_avg[1] * cand.m_avg[1] + cand.m_avg[2] * cand.m_avg[2])
            .sqrt();
    let torque_ok = match torque_tol_apm {
        Some(tol) if tol.is_finite() && tol > 0.0 => cand.max_torque_apm <= tol,
        _ => cand_converged,
    };
    m_dot_h < SADDLE_ANTI_ALIGN_THRESHOLD && m_norm > SADDLE_UNIFORMITY_THRESHOLD && torque_ok
}

/// Extract a unique normalized easy axis `u_K` when the problem defines positive
/// uniaxial anisotropy (`Ku1 > 0`) along a single common direction.
pub fn resolve_uniform_uniaxial_easy_axis(problem: &fullmag_ir::ProblemIR) -> Option<[f64; 3]> {
    let mut resolved: Option<[f64; 3]> = None;
    for magnet in &problem.magnets {
        let Some(mat) = problem.materials.iter().find(|m| m.name == magnet.material) else {
            continue;
        };
        let Some(ku1) = mat.uniaxial_anisotropy.filter(|v| v.is_finite() && *v > 0.0) else {
            continue;
        };
        let _ = ku1;
        let raw_axis = mat.anisotropy_axis.unwrap_or([0.0, 0.0, 1.0]);
        let norm_sq =
            raw_axis[0] * raw_axis[0] + raw_axis[1] * raw_axis[1] + raw_axis[2] * raw_axis[2];
        if !(norm_sq > 1.0e-24) {
            return None;
        }
        let inv = norm_sq.sqrt().recip();
        let unit = [raw_axis[0] * inv, raw_axis[1] * inv, raw_axis[2] * inv];
        if let Some(prev) = resolved {
            let dot = (prev[0] * unit[0] + prev[1] * unit[1] + prev[2] * unit[2]).abs();
            if dot < 0.999 {
                return None;
            }
        } else {
            resolved = Some(unit);
        }
    }
    resolved
}

/// Detector 4b: Hard-axis unloading saddle lock-in condition (T=0 conservative only).
///
/// When sweeping perpendicular to a positive uniaxial easy axis (`|u_H . u_K| < 0.05`)
/// and unloading from saturation (`branch_direction * field_mT <= 0.0`), the uniform
/// state co-aligned with the hard axis (`m || sat_dir`, `|m . u_K| < 0.05`) has
/// identically zero torque yet becomes a saddle for `|H| < H_K = 2 Ku1 / (mu0 Ms)`.
pub fn is_hard_axis_unloading_saddle_locked(
    cand: &PointEnergySnapshot,
    branch_direction: f64,
    u_H: [f64; 3],
    easy_axis_u_k: Option<[f64; 3]>,
    torque_tol_apm: Option<f64>,
    cand_converged: bool,
) -> bool {
    let Some(u_k) = easy_axis_u_k else {
        return false;
    };
    // Only triggers while unloading toward/at H = 0 (descending at H >= 0, ascending at H <= 0).
    if branch_direction * cand.field_mT > 0.0 {
        return false;
    }
    let uh_dot_uk = (u_H[0] * u_k[0] + u_H[1] * u_k[1] + u_H[2] * u_k[2]).abs();
    if uh_dot_uk >= 0.05 {
        return false;
    }
    let m_norm =
        (cand.m_avg[0] * cand.m_avg[0] + cand.m_avg[1] * cand.m_avg[1] + cand.m_avg[2] * cand.m_avg[2])
            .sqrt();
    if m_norm <= SADDLE_UNIFORMITY_THRESHOLD {
        return false;
    }
    let m_dot_uk = (cand.m_avg[0] * u_k[0] + cand.m_avg[1] * u_k[1] + cand.m_avg[2] * u_k[2]).abs();
    if m_dot_uk >= 0.05 {
        return false;
    }
    // Branch saturation direction: descending (dir=-1) starts from +u_H; ascending (dir=+1) from -u_H.
    let sat_dir = [
        -branch_direction * u_H[0],
        -branch_direction * u_H[1],
        -branch_direction * u_H[2],
    ];
    let m_dot_sat =
        cand.m_avg[0] * sat_dir[0] + cand.m_avg[1] * sat_dir[1] + cand.m_avg[2] * sat_dir[2];
    if m_dot_sat <= 0.995 {
        return false;
    }
    match torque_tol_apm {
        Some(tol) if tol.is_finite() && tol > 0.0 => cand.max_torque_apm <= tol,
        _ => cand_converged,
    }
}

/// Acceptance threshold after the stability test proved that a lower state exists:
/// a strict decrease above summation roundoff.
#[inline]
pub fn proven_saddle_accept_drop_j(base: &PointEnergySnapshot, total_moment_am2: f64) -> f64 {
    1.0e-12 * characteristic_energy_scale_j(base, total_moment_am2)
}

/// Variational acceptance threshold for the search kick on lanes without a stability test.
#[inline]
pub fn variational_accept_drop_j(
    base: &PointEnergySnapshot,
    total_moment_am2: f64,
    min_energy_drop_rel: f64,
    min_energy_drop_abs_j: f64,
) -> f64 {
    let e_scale = characteristic_energy_scale_j(base, total_moment_am2);
    (min_energy_drop_rel * e_scale).max(min_energy_drop_abs_j)
}

#[inline]
pub fn is_variational_escape_accepted(
    e_base_j: f64,
    e_probe_j: f64,
    accept_drop_j: f64,
) -> bool {
    e_base_j.is_finite() && e_probe_j.is_finite() && e_probe_j < e_base_j - accept_drop_j
}

/// Deterministic splitmix64 seed derivation for probes / thermal kicks / isothermal chunks.
pub fn derive_supervisor_seed(
    base_seed: u64,
    branch_index: u32,
    attempt_index: u64,
    field_mT: f64,
) -> u64 {
    let mut x = base_seed
        ^ ((branch_index as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15))
        ^ (attempt_index.wrapping_mul(0xBF58_476D_1CE4_E5B9))
        ^ field_mT.to_bits();
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

/// Detector 5 (Tier A — smooth step recovery below `nominal_step_mT`):
/// After shrinking below `nominal_step_mT` at a sharp transition (e.g. vortex nucleation),
/// a smooth linear displacement ramp can have `chi > flat_chi_per_mT` even while each
/// tiny step produces `dm << max_dm`. Allow gentle recovery back toward `nominal_step_mT`
/// (capped at `nominal_step_mT`) when clean steps stay below 25% of all jump thresholds.
pub fn is_clean_recovery_step(
    prev: &PointEnergySnapshot,
    cand: &PointEnergySnapshot,
    adaptive: &AdaptiveFieldStepIR,
    total_moment_am2: f64,
    check_structural_energy: bool,
    had_intervention: bool,
    converged_step_1: bool,
) -> bool {
    if had_intervention || !converged_step_1 {
        return false;
    }
    let dh = (cand.field_mT - prev.field_mT).abs();
    if dh <= FIELD_MATCH_EPS_MT {
        return false;
    }
    let grow = adaptive.grow_factor.max(1.0);
    let dm = vector_diff_norm(cand.m_avg, prev.m_avg);
    let angle_deg = vector_angle_deg(cand.m_avg, prev.m_avg);
    let pred_dm = dm * grow;
    let pred_angle_deg = angle_deg * grow;
    let struct_ok = if check_structural_energy && prev.energies_finite() && cand.energies_finite() {
        let e_scale = characteristic_energy_scale_j(prev, total_moment_am2);
        let de_rel = (cand.e_struct_j() - prev.e_struct_j()).abs() / e_scale;
        de_rel < 0.45 * adaptive.max_structural_energy_jump_rel
            && de_rel * grow < 0.65 * adaptive.max_structural_energy_jump_rel
    } else {
        true
    };
    dm < 0.45 * adaptive.max_dm
        && pred_dm < 0.65 * adaptive.max_dm
        && angle_deg < 0.45 * adaptive.max_angle_deg
        && pred_angle_deg < 0.65 * adaptive.max_angle_deg
        && struct_ok
}

/// Detector 5 (Tier B — saturation plateau acceleration above `nominal_step_mT`):
/// Clean flat plateau step check.
pub fn is_clean_flat_step(
    prev: &PointEnergySnapshot,
    cand: &PointEnergySnapshot,
    adaptive: &AdaptiveFieldStepIR,
    total_moment_am2: f64,
    check_structural_energy: bool,
    had_intervention: bool,
    converged_step_1: bool,
) -> bool {
    if had_intervention || !converged_step_1 {
        return false;
    }
    let dh = (cand.field_mT - prev.field_mT).abs();
    if dh <= FIELD_MATCH_EPS_MT {
        return false;
    }
    let dm = vector_diff_norm(cand.m_avg, prev.m_avg);
    let chi = (cand.m_parallel - prev.m_parallel).abs() / dh;
    let grow = adaptive.grow_factor.max(1.0);
    let effective_flat_dm = adaptive
        .flat_dm
        .max((adaptive.flat_chi_per_mT * dh * 1.05).min(0.35 * adaptive.max_dm));
    let struct_tol =
        FLAT_STRUCTURAL_ENERGY_REL_TOL.max(0.10 * adaptive.max_structural_energy_jump_rel);
    let struct_ok = if check_structural_energy && prev.energies_finite() && cand.energies_finite() {
        let e_scale = characteristic_energy_scale_j(prev, total_moment_am2);
        ((cand.e_struct_j() - prev.e_struct_j()).abs() / e_scale) < struct_tol
    } else {
        true
    };
    dm < effective_flat_dm
        && dm * grow < 0.65 * adaptive.max_dm
        && chi < adaptive.flat_chi_per_mT
        && struct_ok
}

// ---------------------------------------------------------------------------
// In-Place Solver Escalation Ladder
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EscalationLevel {
    /// Authored settle pipeline (level 0).
    Authored,
    /// In-place overdamped LLG fallback with alpha = 0.5, baseline dt.
    LlgAlpha05,
    /// In-place overdamped LLG fallback with alpha = 0.1, dt / 2.
    LlgAlpha01HalfDt,
}

impl EscalationLevel {
    pub fn next(self) -> Option<Self> {
        match self {
            Self::Authored => Some(Self::LlgAlpha05),
            Self::LlgAlpha05 => Some(Self::LlgAlpha01HalfDt),
            Self::LlgAlpha01HalfDt => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Authored => "authored_pipeline",
            Self::LlgAlpha05 => "llg_overdamped_alpha_0.5",
            Self::LlgAlpha01HalfDt => "llg_overdamped_alpha_0.1_half_dt",
        }
    }

    /// Build a concrete `(RelaxationControlIR, alpha_override, timestep_override, trace_step)`
    /// for in-place escalation without rebuilding any persistent backend session.
    pub fn build_override(
        self,
        base_torque_tol_apm: Option<f64>,
        base_max_steps: u64,
        base_dt_s: f64,
        base_max_time_s: Option<f64>,
    ) -> Option<(RelaxationControlIR, f64, f64, SettleStepIR)> {
        let (alpha, dt, target_horizon_s, min_steps_floor, max_steps_floor, max_steps_cap) =
            match self {
                Self::Authored => return None,
                Self::LlgAlpha05 => (0.5, base_dt_s, 8.0e-9_f64, 6_000_u64, 15_000_u64, 200_000_u64),
                Self::LlgAlpha01HalfDt => (
                    0.1,
                    (base_dt_s * 0.5).max(1.0e-16),
                    4.0e-9_f64,
                    6_000_u64,
                    15_000_u64,
                    200_000_u64,
                ),
            };
        let target_min_steps = ((target_horizon_s / dt).ceil() as u64)
            .clamp(min_steps_floor, max_steps_floor);
        let scaled_base = match self {
            Self::LlgAlpha01HalfDt => base_max_steps.saturating_mul(2),
            _ => base_max_steps,
        };
        let max_steps = scaled_base.max(target_min_steps).min(max_steps_cap);
        let horizon_s = (max_steps as f64) * dt;
        let effective_max_time_s = base_max_time_s.map(|t| t.max(horizon_s));
        let torque_tol = base_torque_tol_apm.unwrap_or(1.0);
        let control = RelaxationControlIR {
            algorithm: RelaxationAlgorithmIR::LlgOverdamped,
            stop: RelaxStopIR {
                torque_tolerance_apm: Some(torque_tol),
                energy_tolerance_j: None,
                max_steps: Some(max_steps),
                max_relaxation_time_s: effective_max_time_s,
            },
        };
        let step_ir = SettleStepIR::Relax {
            method: "llg_overdamped".to_string(),
            alpha,
            torque_tolerance: torque_tol,
            max_steps: max_steps.min(u32::MAX as u64) as u32,
            applies_to: None,
            stop_criteria: None,
            timestep_s: Some(dt),
            max_pseudotime_s: None,
            max_physical_time_s: effective_max_time_s,
            on_non_convergence: "continue_with_warning".to_string(),
            retry_timestep_scale: None,
            retry_max_attempts: None,
        };
        Some((control, alpha, dt, step_ir))
    }
}

// ---------------------------------------------------------------------------
// Monotonic Adaptive Branch Spec & Cursor (Milestone-Preserving)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct AdaptiveBranchSpec {
    pub start_mT: f64,
    pub end_mT: f64,
    pub direction: f64,
    pub nominal_step_mT: f64,
    pub min_step_mT: f64,
    pub max_step_mT: f64,
    pub protocol_role: &'static str,
    pub branch_id: &'static str,
    pub branch_ids_start: Option<Vec<String>>,
    pub branch_index: u32,
    pub segment_id: String,
    pub loop_id: String,
    pub skip_duplicate_start: bool,
    pub pinned_fields_mT: Vec<f64>,
    pub dense_windows: Vec<FieldWindowIR>,
    /// Fixed field sequence if adaptive resizing is disabled for this branch.
    pub fixed_fields_mT: Option<Vec<f64>>,
    /// Nominal point count without supervisor acceleration (for `estimated_points_saved`).
    pub nominal_point_count: usize,
}

impl AdaptiveBranchSpec {
    /// Resolve default `(min_step_mT, max_step_mT)` from `AdaptiveFieldStepIR` and `nominal_step_mT`.
    pub fn resolve_step_bounds(
        adaptive: &AdaptiveFieldStepIR,
        nominal_step_mT: f64,
    ) -> (f64, f64) {
        let dh0 = nominal_step_mT.abs().max(1.0e-4);
        let default_min = (dh0 / 16.0).max(0.05).min(dh0);
        let default_max = (dh0 * 4.0).max(10.0).max(dh0);
        let min_step = adaptive.min_step_mT.unwrap_or(default_min).max(1.0e-6);
        let mut max_step = if adaptive.enable_grow {
            adaptive.max_step_mT.unwrap_or(default_max)
        } else {
            adaptive.max_step_mT.unwrap_or(dh0).min(dh0)
        };
        if max_step < min_step {
            max_step = min_step;
        }
        (min_step, max_step)
    }

    /// Collect and sort all pinned milestone fields lying strictly in `(start_mT, end_mT]`.
    pub fn collect_pinned_fields(
        start_mT: f64,
        end_mT: f64,
        direction: f64,
        preserve_exact: &[f64],
        windows: &[FieldWindowIR],
        minor_loops: Option<&[MinorLoopIR]>,
    ) -> Vec<f64> {
        let mut pinned = Vec::new();
        let mut push_if_inside = |val: f64| {
            if !val.is_finite() {
                return;
            }
            let ahead_of_start = (val - start_mT) * direction > FIELD_MATCH_EPS_MT;
            let not_past_end = (end_mT - val) * direction >= -FIELD_MATCH_EPS_MT;
            if ahead_of_start && not_past_end {
                pinned.push(val);
            }
        };

        push_if_inside(end_mT);
        for &f in preserve_exact {
            push_if_inside(f);
        }
        for w in windows {
            push_if_inside(w.center_mT - w.half_width_mT);
            push_if_inside(w.center_mT + w.half_width_mT);
        }
        if let Some(loops) = minor_loops {
            for ml in loops {
                push_if_inside(ml.reversal_mT);
                push_if_inside(ml.return_mT);
            }
        }

        pinned.sort_by(|a, b| {
            if direction >= 0.0 {
                a.total_cmp(b)
            } else {
                b.total_cmp(a)
            }
        });
        let mut deduped: Vec<f64> = Vec::with_capacity(pinned.len());
        for f in pinned {
            if deduped
                .last()
                .is_none_or(|prev| (prev - f).abs() > FIELD_MATCH_EPS_MT)
            {
                deduped.push(f);
            }
        }
        // Ensure exact `end_mT` is the final milestone.
        if deduped
            .last()
            .is_none_or(|last| (last - end_mT).abs() > FIELD_MATCH_EPS_MT)
        {
            if (end_mT - start_mT).abs() > FIELD_MATCH_EPS_MT {
                deduped.push(end_mT);
            }
        } else if let Some(last) = deduped.last_mut() {
            *last = end_mT;
        }
        deduped
    }
}

#[derive(Debug, Clone)]
pub struct AdaptiveBranchCursor {
    spec: AdaptiveBranchSpec,
    current_field_mT: Option<f64>,
    current_step_mT: f64,
    fixed_next_idx: usize,
    finished: bool,
}

impl AdaptiveBranchCursor {
    pub fn new(spec: AdaptiveBranchSpec, already_at_start: bool) -> Self {
        let initial_step = spec
            .nominal_step_mT
            .clamp(spec.min_step_mT, spec.max_step_mT);
        let (current_field_mT, fixed_next_idx, finished) = if let Some(fixed) = &spec.fixed_fields_mT {
            if fixed.is_empty() {
                (None, 0, true)
            } else if already_at_start && spec.skip_duplicate_start {
                let first = fixed[0];
                (Some(first), 1, fixed.len() <= 1)
            } else {
                (None, 0, false)
            }
        } else if already_at_start && spec.skip_duplicate_start {
            let done = (spec.end_mT - spec.start_mT).abs() <= FIELD_MATCH_EPS_MT;
            (Some(spec.start_mT), 0, done)
        } else {
            (None, 0, false)
        };
        Self {
            spec,
            current_field_mT,
            current_step_mT: initial_step,
            fixed_next_idx,
            finished,
        }
    }

    pub fn is_fixed_mode(&self) -> bool {
        self.spec.fixed_fields_mT.is_some()
    }

    pub fn spec(&self) -> &AdaptiveBranchSpec {
        &self.spec
    }

    pub fn current_step_mT(&self) -> f64 {
        self.current_step_mT
    }

    pub fn min_step_mT(&self) -> f64 {
        self.spec.min_step_mT
    }

    pub fn max_step_mT(&self) -> f64 {
        self.spec.max_step_mT
    }

    pub fn is_finished(&self) -> bool {
        self.finished
    }

    pub fn can_shrink(&self) -> bool {
        !self.is_fixed_mode() && self.current_step_mT > self.spec.min_step_mT + 1.0e-12
    }

    pub fn can_grow(&self) -> bool {
        !self.is_fixed_mode() && self.current_step_mT < self.spec.max_step_mT - 1.0e-12
    }

    /// Compute the next candidate field along this monotonic branch without advancing the cursor.
    /// Guarantees pinned milestones (including 0.0 mT, endpoints, window edges, minor-loop points)
    /// are NEVER skipped.
    pub fn peek_next_field_mT(&self) -> Option<f64> {
        if self.finished {
            return None;
        }
        if let Some(fixed) = &self.spec.fixed_fields_mT {
            return fixed.get(self.fixed_next_idx).copied();
        }
        let Some(cur) = self.current_field_mT else {
            return Some(self.spec.start_mT);
        };
        if (self.spec.end_mT - cur) * self.spec.direction <= FIELD_MATCH_EPS_MT {
            return None;
        }

        // Respect authored dense FieldWindow step cap while inside any window.
        let mut effective_step = self.current_step_mT;
        for w in &self.spec.dense_windows {
            let lo = w.center_mT - w.half_width_mT;
            let hi = w.center_mT + w.half_width_mT;
            if cur >= lo - FIELD_MATCH_EPS_MT && cur <= hi + FIELD_MATCH_EPS_MT {
                // Only cap if the step moves strictly inside this window (not leaving at its exit edge).
                let probe_mid = cur + self.spec.direction * 0.5 * effective_step.min(w.step_mT);
                if probe_mid >= lo - FIELD_MATCH_EPS_MT && probe_mid <= hi + FIELD_MATCH_EPS_MT {
                    effective_step = effective_step.min(w.step_mT.max(self.spec.min_step_mT));
                }
            }
        }

        let proposed = cur + self.spec.direction * effective_step;

        // Clamp against the earliest pinned milestone strictly ahead of `cur`.
        for &pin in &self.spec.pinned_fields_mT {
            let dist_to_pin = (pin - cur) * self.spec.direction;
            if dist_to_pin <= FIELD_MATCH_EPS_MT {
                continue;
            }
            let proposed_past_pin = (proposed - pin) * self.spec.direction >= -FIELD_MATCH_EPS_MT;
            if proposed_past_pin {
                return Some(pin);
            }
            // Earliest pin ahead is strictly beyond `proposed`, so no earlier pin can block it.
            break;
        }

        // Clamp to branch endpoint as final safety net.
        if (proposed - self.spec.end_mT) * self.spec.direction >= -FIELD_MATCH_EPS_MT {
            Some(self.spec.end_mT)
        } else {
            Some(proposed)
        }
    }

    /// Commit an accepted field coordinate and advance the cursor.
    pub fn commit_accepted_field(&mut self, accepted_field_mT: f64) {
        self.current_field_mT = Some(accepted_field_mT);
        if let Some(fixed) = &self.spec.fixed_fields_mT {
            self.fixed_next_idx += 1;
            if self.fixed_next_idx >= fixed.len() {
                self.finished = true;
            }
        } else if (self.spec.end_mT - accepted_field_mT) * self.spec.direction <= FIELD_MATCH_EPS_MT
        {
            self.finished = true;
        }
    }

    /// Rewind cursor to an earlier accepted field (used during 2-point rollback).
    pub fn rewind_to_field(&mut self, restored_field_mT: f64) {
        self.current_field_mT = Some(restored_field_mT);
        self.finished = false;
    }

    /// Shrink `current_step_mT` by `shrink_factor` clamped at `min_step_mT`.
    /// Returns `(step_before, step_after)`.
    pub fn shrink_step(&mut self, shrink_factor: f64) -> (f64, f64) {
        let before = self.current_step_mT;
        let after = (before * shrink_factor).max(self.spec.min_step_mT);
        self.current_step_mT = after;
        (before, after)
    }

    /// Set `current_step_mT` directly, clamped to `[min_step_mT, max_step_mT]`.
    /// Returns `(step_before, step_after)`.
    pub fn set_step_mT(&mut self, target_step_mT: f64) -> (f64, f64) {
        let before = self.current_step_mT;
        let after = if target_step_mT.is_finite() {
            target_step_mT.clamp(self.spec.min_step_mT, self.spec.max_step_mT)
        } else {
            before
        };
        self.current_step_mT = after;
        (before, after)
    }

    /// Grow `current_step_mT` by `grow_factor` clamped at `max_step_mT`.
    /// Returns `(step_before, step_after)`.
    pub fn grow_step(&mut self, grow_factor: f64) -> (f64, f64) {
        self.grow_step_capped(grow_factor, self.spec.max_step_mT)
    }

    /// Grow `current_step_mT` by `grow_factor` clamped at `min(max_step_mT, cap_mT)`.
    /// Returns `(step_before, step_after)`.
    pub fn grow_step_capped(&mut self, grow_factor: f64, cap_mT: f64) -> (f64, f64) {
        let before = self.current_step_mT;
        let limit = self.spec.max_step_mT.min(cap_mT.max(self.spec.min_step_mT));
        let after = (before * grow_factor).min(limit).max(before);
        self.current_step_mT = after;
        (before, after)
    }
}

/// Helper to check whether `perturbation_probe` or `thermal_kick` is enabled as `Auto` or `Advise`.
pub fn saddle_detector_enabled(planned: &PlannedHysteresisSupervisorIR) -> bool {
    planned.energy_lyapunov_enabled
        && planned.isothermal.is_none()
        && (planned.perturbation_probe.policy != ToolPolicyIR::Off
            || planned.thermal_kick.policy != ToolPolicyIR::Off)
}

pub fn probe_cadence_satisfied(locked_streak: u32, probe_every_n_locked: u32) -> bool {
    let n = probe_every_n_locked.max(1);
    locked_streak >= 1 && (locked_streak - 1) % n == 0
}

// ---------------------------------------------------------------------------
// Comprehensive Unit Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use fullmag_ir::HysteresisSupervisorModeIR;

    fn sample_planned(mode: HysteresisSupervisorModeIR) -> PlannedHysteresisSupervisorIR {
        PlannedHysteresisSupervisorIR {
            requested_mode: mode,
            resolved_mode: mode,
            active: mode != HysteresisSupervisorModeIR::Off,
            adaptive_step: AdaptiveFieldStepIR::default(),
            solver_escalation: ToolPolicyIR::Auto,
            perturbation_probe: fullmag_ir::SaddleProbeIR::default(),
            thermal_kick: fullmag_ir::ThermalKickPolicyIR::default(),
            isothermal: None,
            grains_policy: ModelRealismPolicyIR::Advise,
            grains_preset: None,
            nucleation_spot_policy: ModelRealismPolicyIR::Advise,
            nucleation_spot: None,
            budget: fullmag_ir::SupervisorBudgetIR::default(),
            thermal_kick_qualified: true,
            thermal_kick_unavailable_reason: None,
            stability_test_qualified: true,
            stability_test_unavailable_reason: None,
            energy_lyapunov_enabled: true,
            energy_lyapunov_disabled_reason: None,
            suppress_auto_posthoc_refinement: true,
            regime: fullmag_ir::HYSTERESIS_SUPERVISOR_REGIME_ZERO_K.to_string(),
            preflight_realism_applied: Vec::new(),
            preflight_symmetry_risk: false,
            preflight_advisories: Vec::new(),
            ring_buffer_slot_count: 3,
            needs_thermal_prealloc: true,
        }
    }

    #[test]
    fn cpu_host_ring_buffer_save_restore_is_bit_exact() {
        let mut ring = CpuHostRingBuffer::new(3, 4).expect("alloc 3 slots");
        let state_a = [
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, -1.0],
            [0.5773502691896257, 0.5773502691896257, 0.5773502691896257],
        ];
        let state_b = [
            [-1.0, 0.0, 0.0],
            [0.0, -1.0, 0.0],
            [0.0, 0.0, 1.0],
            [-0.5773502691896257, 0.5773502691896257, -0.5773502691896257],
        ];
        ring.save_slot(0, &state_a).unwrap();
        ring.save_slot(2, &state_b).unwrap();

        let mut restored = [[0.0; 3]; 4];
        ring.restore_slot(0, &mut restored).unwrap();
        for (got, exp) in restored.iter().zip(state_a.iter()) {
            for c in 0..3 {
                assert_eq!(got[c].to_bits(), exp[c].to_bits());
            }
        }
        ring.restore_slot(2, &mut restored).unwrap();
        for (got, exp) in restored.iter().zip(state_b.iter()) {
            for c in 0..3 {
                assert_eq!(got[c].to_bits(), exp[c].to_bits());
            }
        }
        // Empty slot fails cleanly.
        assert!(ring.restore_slot(1, &mut restored).is_err());
        // Out of range slot fails cleanly.
        assert!(ring.save_slot(3, &state_a).is_err());
        assert!(CpuHostRingBuffer::new(6, 4).is_err());
    }

    #[test]
    fn supervisor_ring_history_tracks_depth_and_probe_scratch_slot() {
        let mut hist = SupervisorRingHistory::new(2);
        assert_eq!(hist.probe_scratch_slot(), 2);

        let s0 = hist.next_save_slot();
        assert_eq!(s0, 0);
        hist.push_saved(s0, 100.0_f64);

        let s1 = hist.next_save_slot();
        assert_eq!(s1, 1);
        hist.push_saved(s1, 90.0_f64);

        assert_eq!(hist.latest(), Some((1, &90.0)));
        assert_eq!(hist.second_latest(), Some((0, &100.0)));

        // Third push wraps cleanly to slot 0 without touching probe scratch slot 2.
        let s2 = hist.next_save_slot();
        assert_eq!(s2, 0);
        hist.push_saved(s2, 80.0_f64);
        assert_eq!(hist.latest(), Some((0, &80.0)));
        assert_eq!(hist.second_latest(), Some((1, &90.0)));

        // 2-point rollback pops latest and exposes m_{i-2} at slot 1.
        assert_eq!(hist.pop_latest(), Some((0, 80.0)));
        assert_eq!(hist.latest(), Some((1, &90.0)));

        // trailing_count counts consecutive matching entries from back.
        let mut hist_flags = SupervisorRingHistory::new(3);
        hist_flags.push_saved(0, true);
        hist_flags.push_saved(1, false);
        hist_flags.push_saved(2, false);
        assert_eq!(hist_flags.trailing_count(|probed| !*probed), 2);
        hist_flags.pop_latest();
        assert_eq!(hist_flags.trailing_count(|probed| !*probed), 1);
        hist_flags.pop_latest();
        assert_eq!(hist_flags.trailing_count(|probed| !*probed), 0);
    }

    #[test]
    fn philox_perturbation_respects_masks_frozen_spins_and_unit_norm() {
        let dims = [4, 4, 1];
        let n = 16;
        let orig = vec![[1.0, 0.0, 0.0]; n];
        let mut active_mask = vec![true; n];
        active_mask[0] = false;
        active_mask[5] = false;
        let mut frozen_mask = vec![false; n];
        frozen_mask[1] = true;
        frozen_mask[7] = true;
        let mut ms_field = vec![8.0e5; n];
        ms_field[2] = 0.0;

        let mut m1 = orig.clone();
        let mut m2 = orig.clone();
        let flags = HYSTERESIS_SUPERVISOR_PERTURB_RANDOM_TRANSVERSE
            | HYSTERESIS_SUPERVISOR_PERTURB_LOW_K_PERIODIC;
        perturb_grid_slice_rayon(
            &mut m1,
            dims,
            Some(&active_mask),
            Some(&frozen_mask),
            Some(&ms_field),
            8.0e5,
            0.05,
            flags,
            1337,
            0,
        );
        perturb_grid_slice_rayon(
            &mut m2,
            dims,
            Some(&active_mask),
            Some(&frozen_mask),
            Some(&ms_field),
            8.0e5,
            0.05,
            flags,
            1337,
            0,
        );
        // Deterministic bit-exactness across repeated calls.
        assert_eq!(m1, m2);

        // Masked, frozen, and zero-Ms spins must remain bit-identical.
        for skip_idx in [0, 1, 2, 5, 7] {
            assert_eq!(m1[skip_idx], orig[skip_idx], "cell {skip_idx} must not move");
        }
        // Active unfrozen positive-Ms spins must remain unit length and move transversely.
        let mut moved = 0usize;
        for idx in 0..n {
            if [0, 1, 2, 5, 7].contains(&idx) {
                continue;
            }
            let norm = (m1[idx][0].powi(2) + m1[idx][1].powi(2) + m1[idx][2].powi(2)).sqrt();
            assert!((norm - 1.0).abs() < 1e-14, "unit norm violated at {idx}");
            if (m1[idx][1].abs() + m1[idx][2].abs()) > 1e-6 {
                moved += 1;
            }
        }
        assert!(moved >= 8, "expected active cells to be perturbed");
    }

    #[test]
    fn zeeman_shift_and_detector_1_energy_monotonicity_are_exact() {
        let total_moment_am2 = 8.0e5 * 1.0e-21; // 8e-16 A*m^2
        let h_prev_apm = [0.05 / MU0, 0.0, 0.0]; // +50 mT
        let h_cand_apm = [0.04 / MU0, 0.0, 0.0]; // +40 mT
        let e_struct = 1.0e-18;
        let e_z_prev = -MU0 * total_moment_am2 * h_prev_apm[0];
        let e_z_cand_same_m = -MU0 * total_moment_am2 * h_cand_apm[0];

        let prev = PointEnergySnapshot {
            field_mT: 50.0,
            h_ext_apm: h_prev_apm,
            m_avg: [1.0, 0.0, 0.0],
            m_parallel: 1.0,
            e_ex_j: e_struct,
            e_demag_j: 0.0,
            e_ani_j: 0.0,
            e_dmi_j: 0.0,
            e_zeeman_j: e_z_prev,
            e_tot_j: e_struct + e_z_prev,
            max_torque_apm: 1e-4,
        };

        let shifted = zeeman_shifted_energy_j(&prev, h_cand_apm, total_moment_am2);
        assert!((shifted - (e_struct + e_z_cand_same_m)).abs() < 1e-30);

        // Candidate with lower energy passes Detector 1.
        let mut cand_ok = prev;
        cand_ok.field_mT = 40.0;
        cand_ok.h_ext_apm = h_cand_apm;
        cand_ok.e_zeeman_j = e_z_cand_same_m;
        cand_ok.e_tot_j = e_struct + e_z_cand_same_m - 1.0e-20;
        assert!(check_energy_monotonicity_violation(&prev, &cand_ok, total_moment_am2).is_none());

        // Candidate with energy noticeably above E(m_{i-1}; h_cand) triggers Detector 1.
        let mut cand_bad = cand_ok;
        cand_bad.e_tot_j = e_struct + e_z_cand_same_m + 1.0e-19;
        assert!(check_energy_monotonicity_violation(&prev, &cand_bad, total_moment_am2).is_some());
    }

    #[test]
    fn detectors_3_4_5_state_transitions_match_contract() {
        let total_moment = 1.0e-15;
        let adaptive = AdaptiveFieldStepIR::default();
        let prev = PointEnergySnapshot {
            field_mT: -10.0,
            h_ext_apm: [-0.01 / MU0, 0.0, 0.0],
            m_avg: [1.0, 0.0, 0.0],
            m_parallel: 1.0,
            e_ex_j: 0.0,
            e_demag_j: 1.0e-17,
            e_ani_j: 0.0,
            e_dmi_j: 0.0,
            e_zeeman_j: 1.0e-17,
            e_tot_j: 2.0e-17,
            max_torque_apm: 1e-3,
        };

        // Detector 3: large dm jump triggers.
        let mut cand_jump = prev;
        cand_jump.field_mT = -15.0;
        cand_jump.m_avg = [0.85, 0.5, 0.0];
        let ov = check_overshoot_jump(&prev, &cand_jump, &adaptive, total_moment, true);
        assert!(ov.triggered);
        assert!(ov.dm > adaptive.max_dm);

        // Detector 4: anti-aligned uniform low-torque on descending branch triggers lock-in.
        assert!(is_anti_aligned_saddle_locked(
            &prev,
            -1.0,
            [1.0, 0.0, 0.0],
            0.5,
            Some(1.0),
            true,
        ));
        // On ascending branch at negative field, branch_direction * field < 0 -> not locked.
        assert!(!is_anti_aligned_saddle_locked(
            &prev,
            1.0,
            [1.0, 0.0, 0.0],
            0.5,
            Some(1.0),
            true,
        ));
        // Cadence every 2 locked points: triggers on 1, 3, 5, skips 2, 4.
        assert!(probe_cadence_satisfied(1, 2));
        assert!(!probe_cadence_satisfied(2, 2));
        assert!(probe_cadence_satisfied(3, 2));

        // Detector 4b: hard-axis unloading saddle (m || +Y, easy axis +X, descending at H = +80 mT).
        let hard_locked = PointEnergySnapshot {
            field_mT: 80.0,
            h_ext_apm: [0.0, 0.08 / MU0, 0.0],
            m_avg: [0.0, 1.0, 0.0],
            m_parallel: 1.0,
            e_ex_j: 0.0,
            e_demag_j: 0.0,
            e_ani_j: 4.0e-18,
            e_dmi_j: 0.0,
            e_zeeman_j: -6.4e-18,
            e_tot_j: -2.4e-18,
            max_torque_apm: 1e-4,
        };
        assert!(is_hard_axis_unloading_saddle_locked(
            &hard_locked,
            -1.0,
            [0.0, 1.0, 0.0],
            Some([1.0, 0.0, 0.0]),
            Some(1.0),
            true,
        ));
        // Once tilted off hard axis (|m . u_K| = 0.25 >= 0.05), Detector 4b turns off.
        let mut hard_tilted = hard_locked;
        hard_tilted.m_avg = [0.25, (1.0_f64 - 0.0625).sqrt(), 0.0];
        assert!(!is_hard_axis_unloading_saddle_locked(
            &hard_tilted,
            -1.0,
            [0.0, 1.0, 0.0],
            Some([1.0, 0.0, 0.0]),
            Some(1.0),
            true,
        ));
        // Easy-axis sweep never triggers Detector 4b.
        assert!(!is_hard_axis_unloading_saddle_locked(
            &hard_locked,
            -1.0,
            [1.0, 0.0, 0.0],
            Some([1.0, 0.0, 0.0]),
            Some(1.0),
            true,
        ));

        // Detector 5: tiny dm & susceptibility is clean flat.
        let mut cand_flat = prev;
        cand_flat.field_mT = -15.0;
        cand_flat.m_avg = [0.999, 0.0, 0.0];
        cand_flat.m_parallel = 0.999;
        assert!(is_clean_flat_step(
            &prev,
            &cand_flat,
            &adaptive,
            total_moment,
            true,
            false,
            true,
        ));
        assert!(!is_clean_flat_step(
            &prev,
            &cand_flat,
            &adaptive,
            total_moment,
            true,
            true,
            true,
        ));
    }

    #[test]
    fn adaptive_cursor_never_skips_zero_mT_endpoints_windows_or_minor_loops() {
        let windows = vec![FieldWindowIR {
            center_mT: -20.0,
            half_width_mT: 5.0,
            step_mT: 2.0,
            reason: "switching_region".to_string(),
            priority: None,
        }];
        let minor_loops = vec![MinorLoopIR {
            reversal_mT: -33.0,
            return_mT: 15.0,
            intermediate_fields_mT: vec![],
            continuation_policy: "recoil_only".to_string(),
        }];
        let pinned = AdaptiveBranchSpec::collect_pinned_fields(
            100.0,
            -100.0,
            -1.0,
            &[0.0],
            &windows,
            Some(&minor_loops),
        );
        let spec = AdaptiveBranchSpec {
            start_mT: 100.0,
            end_mT: -100.0,
            direction: -1.0,
            nominal_step_mT: 10.0,
            min_step_mT: 1.0,
            max_step_mT: 40.0,
            protocol_role: "major_descending",
            branch_id: "descending",
            branch_ids_start: None,
            branch_index: 0,
            segment_id: "major_descending_0".to_string(),
            loop_id: "major_loop_0".to_string(),
            skip_duplicate_start: false,
            pinned_fields_mT: pinned,
            dense_windows: windows,
            fixed_fields_mT: None,
            nominal_point_count: 21,
        };
        let mut cursor = AdaptiveBranchCursor::new(spec, false);
        let mut visited = Vec::new();
        while let Some(field) = cursor.peek_next_field_mT() {
            visited.push(field);
            cursor.commit_accepted_field(field);
            // Aggressively accelerate every step to stress milestone clamping.
            cursor.grow_step(2.0);
        }
        assert!(visited.iter().any(|f| (*f - 100.0).abs() < 1e-9));
        assert!(visited.iter().any(|f| (*f - 15.0).abs() < 1e-9));
        assert!(visited.iter().any(|f| f.abs() < 1e-9)); // exact 0.0 mT
        assert!(visited.iter().any(|f| (*f - (-15.0)).abs() < 1e-9)); // window upper edge
        assert!(visited.iter().any(|f| (*f - (-25.0)).abs() < 1e-9)); // window lower edge
        assert!(visited.iter().any(|f| (*f - (-33.0)).abs() < 1e-9)); // minor loop reversal
        assert!(visited.iter().any(|f| (*f - (-100.0)).abs() < 1e-9));
        // Monotonically decreasing.
        for pair in visited.windows(2) {
            assert!(pair[1] < pair[0] - 1e-9);
        }
    }

    #[test]
    fn recorder_emits_live_jsonl_and_finalized_json_artifacts() {
        let dir = tempfile::tempdir().expect("tempdir");
        let planned = sample_planned(HysteresisSupervisorModeIR::Auto);
        let mut recorder = HysteresisSupervisorRecorder::new(&planned, dir.path()).unwrap();
        recorder.emit(
            Some("descending"),
            None,
            None,
            -25.0,
            Some(5.0),
            Some(2.5),
            "overshoot_jump",
            "rollback_and_shrink",
            "rejected",
            HysteresisSupervisorEventMetrics {
                dm: Some(0.18),
                angle_deg: Some(22.5),
                ..Default::default()
            },
            "Overshoot detected; rolling back and halving dH",
            None,
        );
        recorder.summary.rollbacks = 1;
        recorder.summary.step_shrinks = 1;
        recorder.summary.rejected_candidates = 1;
        recorder.flush_artifacts().unwrap();

        let live_content =
            fs::read_to_string(dir.path().join(HYSTERESIS_SUPERVISOR_LIVE_JSONL_FILENAME)).unwrap();
        let live_lines: Vec<&str> = live_content.lines().collect();
        assert_eq!(live_lines.len(), 1);
        let parsed_live: HysteresisSupervisorEvent = serde_json::from_str(live_lines[0]).unwrap();
        assert_eq!(parsed_live.seq, 1);
        assert_eq!(parsed_live.schema_version, HYSTERESIS_SUPERVISOR_LOG_SCHEMA_VERSION);
        assert_eq!(parsed_live.detector, "overshoot_jump");

        let log_json: HysteresisSupervisorLogArtifact = serde_json::from_str(
            &fs::read_to_string(dir.path().join(HYSTERESIS_SUPERVISOR_LOG_FILENAME)).unwrap(),
        )
        .unwrap();
        assert_eq!(log_json.events.len(), 1);

        let summary_json: HysteresisSupervisorSummary = serde_json::from_str(
            &fs::read_to_string(dir.path().join(HYSTERESIS_SUPERVISOR_SUMMARY_FILENAME)).unwrap(),
        )
        .unwrap();
        assert_eq!(
            summary_json.schema_version,
            HYSTERESIS_SUPERVISOR_SUMMARY_SCHEMA_VERSION
        );
        assert_eq!(summary_json.rollbacks, 1);
        assert_eq!(summary_json.mode, "auto");
    }
}
