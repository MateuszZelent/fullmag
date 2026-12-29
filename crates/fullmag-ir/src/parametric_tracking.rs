//! Shared parametric mode-transport tracking, switching-boundary, and sweep-policy
//! IR types (ADR 0093 §7, Physics Note 0835, Parametric Study Loops v1).
//!
//! These contracts live in `fullmag-ir` so `fullmag-authoring`, `fullmag-plan`,
//! `fullmag-runner`, `fullmag-application`, and `fullmag-api` stay strictly acyclic
//! while sharing one authoritative vocabulary. Legacy standalone `k`-only
//! `ModeTrackingIR` in `eigen_contract.rs` (`overlap_floor = 0.50`) remains
//! untouched for backward compatibility.

use crate::eigen_contract::ModeTrackingMethodIR;
use crate::hysteresis_supervisor::HysteresisSupervisorIR;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

fn default_true() -> bool {
    true
}

fn default_parametric_tracking_method() -> ModeTrackingMethodIR {
    ModeTrackingMethodIR::OverlapHungarian
}

fn default_parametric_track_axes() -> Vec<String> {
    vec!["k".to_string()]
}

fn default_parametric_overlap_floor() -> f64 {
    0.55
}

fn default_switching_threshold() -> f64 {
    0.35
}

fn default_antiparallel_eps() -> f64 {
    1.0e-6
}

fn default_parametric_max_branch_gap() -> u32 {
    1
}

fn default_bisection_max_depth() -> u8 {
    3
}

fn default_bisection_max_additional_cases() -> u32 {
    16
}

fn default_bisection_overlap_trigger() -> f64 {
    0.75
}

fn default_bisection_equilibrium_jump_trigger() -> f64 {
    0.15
}

/// Type alias preserving the shared `ModeTrackingMethodIR` enum variants in
/// parametric mode tracking and OpenAPI schemas.
pub type ParametricModeTrackingMethodIR = ModeTrackingMethodIR;

/// Parametric parallel-transport mode tracking configuration (Note 0835 §4).
///
/// Uses the squared normalized overlap metric with canonical default
/// `overlap_floor = 0.55` (distinct from legacy standalone `k`-only
/// `ModeTrackingIR::overlap_floor = 0.50`).
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ParametricModeTrackingIR {
    #[serde(default = "default_parametric_tracking_method")]
    pub method: ParametricModeTrackingMethodIR,
    #[serde(default = "default_parametric_track_axes")]
    pub track_axes: Vec<String>,
    #[serde(default = "default_parametric_overlap_floor")]
    pub overlap_floor: f64,
    #[serde(default = "default_switching_threshold")]
    pub switching_threshold: f64,
    #[serde(default = "default_antiparallel_eps")]
    pub antiparallel_eps: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frequency_window_hz: Option<f64>,
    #[serde(default = "default_parametric_max_branch_gap")]
    pub max_branch_gap: u32,
    #[serde(default = "default_true")]
    pub plaquette_holonomy_check: bool,
}

impl Default for ParametricModeTrackingIR {
    fn default() -> Self {
        Self {
            method: default_parametric_tracking_method(),
            track_axes: default_parametric_track_axes(),
            overlap_floor: default_parametric_overlap_floor(),
            switching_threshold: default_switching_threshold(),
            antiparallel_eps: default_antiparallel_eps(),
            frequency_window_hz: None,
            max_branch_gap: default_parametric_max_branch_gap(),
            plaquette_holonomy_check: true,
        }
    }
}

impl ParametricModeTrackingIR {
    /// Validate all numerical bounds per Physics Note 0835 §4 and §6.
    pub fn validate(&self) -> Result<(), String> {
        if self.track_axes.is_empty() {
            return Err("mode_tracking.track_axes must not be empty".to_string());
        }
        let mut seen = BTreeSet::new();
        for (idx, axis) in self.track_axes.iter().enumerate() {
            let trimmed = axis.trim();
            if trimmed.is_empty() {
                return Err(format!(
                    "mode_tracking.track_axes[{idx}] must not be empty"
                ));
            }
            if axis != trimmed {
                return Err(format!(
                    "mode_tracking.track_axes[{idx}] ('{axis}') must not contain leading or trailing whitespace"
                ));
            }
            if !seen.insert(axis.as_str()) {
                return Err(format!(
                    "mode_tracking.track_axes contains duplicate axis '{axis}'"
                ));
            }
        }
        if !self.overlap_floor.is_finite() || !(0.0..=1.0).contains(&self.overlap_floor) {
            return Err(format!(
                "mode_tracking.overlap_floor must be finite and in [0.0, 1.0], got {}",
                self.overlap_floor
            ));
        }
        if !self.switching_threshold.is_finite()
            || self.switching_threshold <= 0.0
            || self.switching_threshold > 2.0
        {
            return Err(format!(
                "mode_tracking.switching_threshold must be finite and in (0.0, 2.0], got {}",
                self.switching_threshold
            ));
        }
        if !self.antiparallel_eps.is_finite()
            || self.antiparallel_eps <= 0.0
            || self.antiparallel_eps > 1.0e-2
        {
            return Err(format!(
                "mode_tracking.antiparallel_eps must be finite and in (0.0, 1e-2], got {}",
                self.antiparallel_eps
            ));
        }
        if let Some(window) = self.frequency_window_hz {
            if !window.is_finite() || window <= 0.0 {
                return Err(format!(
                    "mode_tracking.frequency_window_hz must be finite and > 0.0, got {window}"
                ));
            }
        }
        Ok(())
    }
}

/// Discontinuous magnetic switching boundary marker emitted between adjacent
/// parameter steps (Note 0835 Eq. `eq-switching-boundary-trigger`).
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SwitchingBoundaryMarkerIR {
    pub axis_index: usize,
    pub between_samples: (usize, usize),
    pub max_delta_m: f64,
    pub antiparallel_triggered: bool,
}

/// Diagnostic warning for a $2 \times 2$ elementary plaquette on a 2D
/// $(B, \mathbf{k})$ parameter sheet (non-trivial permutation holonomy or
/// incomplete plaquette boundary).
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PlaquetteHolonomyWarningIR {
    pub axis0_index: usize,
    pub k_index: usize,
    pub kind: String,
    pub detail: String,
}

/// Per-point tracked branch assignment record across a 1D or 2D parametric sweep.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TrackedParametricPointIR {
    pub case_index: u32,
    pub k_index: u32,
    pub raw_mode_index: u32,
    pub branch_id: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overlap_prev_axis0: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overlap_prev_k: Option<f64>,
}

/// 1D parametric tracking summary along a single swept axis.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TrackedParametricSummary1DIR {
    pub axis_len: usize,
    pub mode_count: usize,
    pub matched_min_overlap_per_interval: Vec<Option<f64>>,
    pub unmatched_count_per_interval: Vec<usize>,
    pub max_delta_m_per_interval: Vec<f64>,
    pub switching_boundaries: Vec<SwitchingBoundaryMarkerIR>,
    pub points: Vec<TrackedParametricPointIR>,
}

/// 2D parametric sheet tracking summary across `(axis0, k)`.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TrackedParametricSheets2DIR {
    pub axis0_len: usize,
    pub k_len: usize,
    pub mode_count: usize,
    pub switching_boundaries: Vec<SwitchingBoundaryMarkerIR>,
    pub holonomy_warnings: Vec<PlaquetteHolonomyWarningIR>,
    pub points: Vec<TrackedParametricPointIR>,
}

/// Typed inter-case port handoff rule for continuation sweep policies.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct PortCarryRule {
    pub from_stage_id: String,
    pub from_port: String,
    pub to_stage_id: String,
    pub to_port: String,
}

impl PortCarryRule {
    pub fn validate(&self) -> Result<(), String> {
        if self.from_stage_id.trim().is_empty() {
            return Err("carry_ports[].from_stage_id must not be empty".to_string());
        }
        if self.from_port.trim().is_empty() {
            return Err("carry_ports[].from_port must not be empty".to_string());
        }
        if self.to_stage_id.trim().is_empty() {
            return Err("carry_ports[].to_stage_id must not be empty".to_string());
        }
        if self.to_port.trim().is_empty() {
            return Err("carry_ports[].to_port must not be empty".to_string());
        }
        Ok(())
    }
}

/// Deterministic initial-state seed for `SweepStatePolicy::Independent`.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum SweepInitialStateSeed {
    #[default]
    AuthoredInitialState,
    PinnedArtifact {
        artifact_id: String,
        content_sha256: String,
    },
}

impl SweepInitialStateSeed {
    pub fn validate(&self) -> Result<(), String> {
        match self {
            Self::AuthoredInitialState => Ok(()),
            Self::PinnedArtifact {
                artifact_id,
                content_sha256,
            } => {
                if artifact_id.trim().is_empty() {
                    return Err("state_policy.seed.artifact_id must not be empty".to_string());
                }
                if content_sha256.len() != 64
                    || !content_sha256.bytes().all(|b| b.is_ascii_hexdigit())
                {
                    return Err(
                        "state_policy.seed.content_sha256 must be a 64-character hex SHA-256 digest"
                            .to_string(),
                    );
                }
                Ok(())
            }
        }
    }
}

/// Inter-case causal state and legal parallelism policy (ADR 0093 §2, spec §2.3).
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum SweepStatePolicy {
    Independent {
        #[serde(default)]
        seed: SweepInitialStateSeed,
    },
    Continuation {
        #[serde(default)]
        carry_ports: Vec<PortCarryRule>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rollback_supervisor: Option<HysteresisSupervisorIR>,
    },
    PipelinedContinuation {
        #[serde(default)]
        carry_ports: Vec<PortCarryRule>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rollback_supervisor: Option<HysteresisSupervisorIR>,
        sequential_prefix_until_stage_id: String,
    },
}

/// Three-level mesh & equilibrium invalidation scope (ADR 0093 §3, spec §2.3).
///
/// Ordered strictly by invalidation severity:
/// `SpectralOnly < EquilibriumFixedMesh < GeometryAndMesh`.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum SweepInvalidationScope {
    SpectralOnly,
    EquilibriumFixedMesh,
    GeometryAndMesh,
}

impl SweepInvalidationScope {
    pub const fn max_severity(self, other: Self) -> Self {
        if self as u8 >= other as u8 {
            self
        } else {
            other
        }
    }
}

/// Retention selector for 3D eigenmode eigenvector chunks (ADR 0093 §4).
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum ModalFieldRetentionKind {
    #[default]
    All,
    TopModes,
    Stride,
    SpectrumOnly,
}

/// Complete modal and equilibrium 3D field retention policy (spec §2.2).
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ModalFieldRetentionPolicy {
    #[serde(default)]
    pub policy: ModalFieldRetentionKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub top_k: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stride: Option<u32>,
    #[serde(default = "default_true")]
    pub store_equilibrium_m: bool,
}

impl Default for ModalFieldRetentionPolicy {
    fn default() -> Self {
        Self {
            policy: ModalFieldRetentionKind::All,
            top_k: None,
            stride: None,
            store_equilibrium_m: true,
        }
    }
}

impl ModalFieldRetentionPolicy {
    pub fn validate(&self) -> Result<(), String> {
        match self.policy {
            ModalFieldRetentionKind::All | ModalFieldRetentionKind::SpectrumOnly => {
                if self.top_k.is_some() {
                    return Err(format!(
                        "field_retention.top_k must be None when policy is {:?}",
                        self.policy
                    ));
                }
                if self.stride.is_some() {
                    return Err(format!(
                        "field_retention.stride must be None when policy is {:?}",
                        self.policy
                    ));
                }
            }
            ModalFieldRetentionKind::TopModes => {
                match self.top_k {
                    Some(k) if k >= 1 => {}
                    _ => {
                        return Err(
                            "field_retention.top_k must be >= 1 when policy is top_modes"
                                .to_string(),
                        );
                    }
                }
                if self.stride.is_some() {
                    return Err(
                        "field_retention.stride must be None when policy is top_modes".to_string(),
                    );
                }
            }
            ModalFieldRetentionKind::Stride => {
                match self.stride {
                    Some(s) if s >= 1 => {}
                    _ => {
                        return Err(
                            "field_retention.stride must be >= 1 when policy is stride".to_string(),
                        );
                    }
                }
                if self.top_k.is_some() {
                    return Err(
                        "field_retention.top_k must be None when policy is stride".to_string(),
                    );
                }
            }
        }
        Ok(())
    }
}

/// Optional adaptive midpoint bisection policy (spec §7.1).
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct AdaptiveBisectionPolicyIR {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_bisection_max_depth")]
    pub max_depth: u8,
    #[serde(default = "default_bisection_max_additional_cases")]
    pub max_additional_cases: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_step_si: Option<f64>,
    #[serde(default = "default_bisection_overlap_trigger")]
    pub overlap_trigger_threshold: f64,
    #[serde(default = "default_bisection_equilibrium_jump_trigger")]
    pub equilibrium_jump_trigger: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub soft_mode_frequency_hz: Option<f64>,
    #[serde(default = "default_true")]
    pub holonomy_trigger: bool,
}

impl Default for AdaptiveBisectionPolicyIR {
    fn default() -> Self {
        Self {
            enabled: false,
            max_depth: default_bisection_max_depth(),
            max_additional_cases: default_bisection_max_additional_cases(),
            min_step_si: None,
            overlap_trigger_threshold: default_bisection_overlap_trigger(),
            equilibrium_jump_trigger: default_bisection_equilibrium_jump_trigger(),
            soft_mode_frequency_hz: None,
            holonomy_trigger: true,
        }
    }
}

impl AdaptiveBisectionPolicyIR {
    /// Validate domain constraints per spec §7.1.
    pub fn validate(&self) -> Result<(), String> {
        if !(1..=8).contains(&self.max_depth) {
            return Err(format!(
                "adaptive_bisection.max_depth must be in [1, 8], got {}",
                self.max_depth
            ));
        }
        if !(1..=512).contains(&self.max_additional_cases) {
            return Err(format!(
                "adaptive_bisection.max_additional_cases must be in [1, 512], got {}",
                self.max_additional_cases
            ));
        }
        match self.min_step_si {
            Some(step) if !step.is_finite() || step <= 0.0 => {
                return Err(format!(
                    "adaptive_bisection.min_step_si must be finite and > 0.0, got {step}"
                ));
            }
            None if self.enabled => {
                return Err(
                    "adaptive_bisection.min_step_si is required when adaptive_bisection.enabled=true"
                        .to_string(),
                );
            }
            _ => {}
        }
        if !self.overlap_trigger_threshold.is_finite()
            || self.overlap_trigger_threshold <= 0.0
            || self.overlap_trigger_threshold >= 1.0
        {
            return Err(format!(
                "adaptive_bisection.overlap_trigger_threshold must be finite and in (0.0, 1.0), got {}",
                self.overlap_trigger_threshold
            ));
        }
        if !self.equilibrium_jump_trigger.is_finite()
            || self.equilibrium_jump_trigger <= 0.0
            || self.equilibrium_jump_trigger >= 2.0
        {
            return Err(format!(
                "adaptive_bisection.equilibrium_jump_trigger must be finite and in (0.0, 2.0), got {}",
                self.equilibrium_jump_trigger
            ));
        }
        if let Some(freq) = self.soft_mode_frequency_hz {
            if !freq.is_finite() || freq <= 0.0 {
                return Err(format!(
                    "adaptive_bisection.soft_mode_frequency_hz must be finite and > 0.0, got {freq}"
                ));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ModeTrackingIR;

    #[test]
    fn parametric_tracking_defaults_differ_from_legacy_k_only_tracking() {
        let legacy = ModeTrackingIR::default();
        assert!((legacy.overlap_floor - 0.50).abs() < 1e-12);

        let parametric = ParametricModeTrackingIR::default();
        assert_eq!(parametric.method, ModeTrackingMethodIR::OverlapHungarian);
        assert_eq!(parametric.track_axes, vec!["k"]);
        assert!((parametric.overlap_floor - 0.55).abs() < 1e-12);
        assert!((parametric.switching_threshold - 0.35).abs() < 1e-12);
        assert!((parametric.antiparallel_eps - 1e-6).abs() < 1e-15);
        assert_eq!(parametric.frequency_window_hz, None);
        assert_eq!(parametric.max_branch_gap, 1);
        assert!(parametric.plaquette_holonomy_check);
        assert!(parametric.validate().is_ok());
    }

    #[test]
    fn parametric_tracking_validation_rejects_out_of_domain_parameters() {
        let mut cfg = ParametricModeTrackingIR::default();
        cfg.track_axes = vec![];
        assert!(cfg.validate().is_err());

        cfg = ParametricModeTrackingIR::default();
        cfg.track_axes = vec!["B_ext_x".into(), "B_ext_x".into()];
        assert!(cfg.validate().is_err());

        for untrimmed in [" k", "k ", " B_ext_x "] {
            cfg = ParametricModeTrackingIR::default();
            cfg.track_axes = vec![untrimmed.into()];
            assert!(
                cfg.validate().is_err(),
                "untrimmed track_axes entry '{untrimmed}' must fail validation"
            );
        }

        for bad_floor in [-0.01, 1.01, f64::NAN, f64::INFINITY] {
            cfg = ParametricModeTrackingIR::default();
            cfg.overlap_floor = bad_floor;
            assert!(cfg.validate().is_err());
        }

        for bad_switch in [0.0, -0.1, 2.1, f64::NAN] {
            cfg = ParametricModeTrackingIR::default();
            cfg.switching_threshold = bad_switch;
            assert!(cfg.validate().is_err());
        }

        for bad_eps in [0.0, -1e-6, 0.05, f64::NAN] {
            cfg = ParametricModeTrackingIR::default();
            cfg.antiparallel_eps = bad_eps;
            assert!(cfg.validate().is_err());
        }

        for bad_win in [0.0, -10.0, f64::NAN] {
            cfg = ParametricModeTrackingIR::default();
            cfg.frequency_window_hz = Some(bad_win);
            assert!(cfg.validate().is_err());
        }
    }

    #[test]
    fn invalidation_scope_orders_by_severity() {
        assert!(SweepInvalidationScope::SpectralOnly < SweepInvalidationScope::EquilibriumFixedMesh);
        assert!(
            SweepInvalidationScope::EquilibriumFixedMesh < SweepInvalidationScope::GeometryAndMesh
        );
        assert_eq!(
            SweepInvalidationScope::SpectralOnly
                .max_severity(SweepInvalidationScope::GeometryAndMesh),
            SweepInvalidationScope::GeometryAndMesh
        );
    }

    #[test]
    fn modal_field_retention_and_adaptive_bisection_validate_strictly() {
        assert!(ModalFieldRetentionPolicy::default().validate().is_ok());

        let bad_top = ModalFieldRetentionPolicy {
            policy: ModalFieldRetentionKind::TopModes,
            top_k: Some(0),
            stride: None,
            store_equilibrium_m: true,
        };
        assert!(bad_top.validate().is_err());

        let bad_stride = ModalFieldRetentionPolicy {
            policy: ModalFieldRetentionKind::Stride,
            top_k: Some(4),
            stride: Some(2),
            store_equilibrium_m: true,
        };
        assert!(bad_stride.validate().is_err());

        assert!(AdaptiveBisectionPolicyIR::default().validate().is_ok());
        let enabled_no_step = AdaptiveBisectionPolicyIR {
            enabled: true,
            min_step_si: None,
            ..AdaptiveBisectionPolicyIR::default()
        };
        assert!(enabled_no_step.validate().is_err());

        let enabled_valid = AdaptiveBisectionPolicyIR {
            enabled: true,
            min_step_si: Some(10.0),
            ..AdaptiveBisectionPolicyIR::default()
        };
        assert!(enabled_valid.validate().is_ok());
    }

    #[cfg(feature = "openapi")]
    #[test]
    fn parametric_tracking_openapi_schema_preserves_typed_method_enum() {
        use utoipa::PartialSchema;
        let schema = serde_json::to_value(ParametricModeTrackingIR::schema())
            .expect("serialize ParametricModeTrackingIR OpenAPI schema");
        let method_schema = &schema["properties"]["method"];
        assert!(
            method_schema.get("$ref").is_some(),
            "method property should reference typed ModeTrackingMethodIR enum schema, got: {method_schema}"
        );
        let enum_schema = serde_json::to_value(ModeTrackingMethodIR::schema())
            .expect("serialize ModeTrackingMethodIR OpenAPI schema");
        let variants = enum_schema["enum"]
            .as_array()
            .expect("ModeTrackingMethodIR schema should declare enum variants");
        assert!(variants.iter().any(|v| v == "overlap_hungarian"));
        assert!(variants.iter().any(|v| v == "overlap_greedy"));
    }
}
