//! Parametric study-loop invalidation classification and execution DAG expansion
//! (ADR 0093 §2–§3, Parametric Study Loops v1 §2.2–§2.4).

use fullmag_authoring::{
    PrimitiveStageNode, StudyPipelineNode, StudyPrimitiveStageKind, SweepCombinator,
    SweepComputeRoutingSpec, SweepInvalidationScope, SweepLoopNode, SweepStatePolicy,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

pub const MAX_SWEEP_NESTING_DEPTH: usize = 4;
pub const MAX_SWEEP_TOTAL_CASES: usize = 10_000;
pub const PURE_CONTINUATION_CLAMPING_REASON: &str = "pure_continuation_chain_serial";
/// Maximum number of frequencies accepted by one frequency-response stage.
pub const MAX_SWEEP_FREQUENCY_BAND_SIZE: usize = 252;

/// Fail-closed planning errors for `SweepLoopNode` classification and DAG expansion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SweepPlanError {
    InvalidTargetPath {
        axis_name: String,
        target_path: String,
        reason: String,
    },
    MaxNestingDepthExceeded {
        sweep_id: String,
        max_depth: usize,
    },
    InvalidAxis {
        sweep_id: String,
        axis_name: String,
        reason: String,
    },
    CombinatorLengthMismatch {
        sweep_id: String,
        expected: usize,
        found: usize,
        axis_name: String,
    },
    CaseLimitExceeded {
        sweep_id: String,
        total_cases: usize,
        max_cases: usize,
    },
    InvalidPolicy {
        sweep_id: String,
        reason: String,
    },
    InvalidRouting {
        sweep_id: String,
        reason: String,
    },
    InvalidRetention {
        sweep_id: String,
        reason: String,
    },
    InvalidAdaptiveBisection {
        sweep_id: String,
        reason: String,
    },
    EmptyChildren {
        sweep_id: String,
    },
    DuplicateIdentifier {
        sweep_id: String,
        identifier: String,
    },
}

impl fmt::Display for SweepPlanError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidTargetPath {
                axis_name,
                target_path,
                reason,
            } => write!(
                f,
                "invalid sweep target_path '{target_path}' on axis '{axis_name}': {reason}"
            ),
            Self::MaxNestingDepthExceeded {
                sweep_id,
                max_depth,
            } => write!(
                f,
                "sweep '{sweep_id}' exceeds maximum allowed nesting depth of {max_depth}"
            ),
            Self::InvalidAxis {
                sweep_id,
                axis_name,
                reason,
            } => write!(
                f,
                "invalid axis '{axis_name}' in sweep '{sweep_id}': {reason}"
            ),
            Self::CombinatorLengthMismatch {
                sweep_id,
                expected,
                found,
                axis_name,
            } => write!(
                f,
                "sweep '{sweep_id}' zip combinator length mismatch on axis '{axis_name}': expected {expected}, found {found}"
            ),
            Self::CaseLimitExceeded {
                sweep_id,
                total_cases,
                max_cases,
            } => write!(
                f,
                "sweep '{sweep_id}' expands to {total_cases} cases, exceeding cap of {max_cases}"
            ),
            Self::InvalidPolicy { sweep_id, reason } => {
                write!(f, "invalid state_policy in sweep '{sweep_id}': {reason}")
            }
            Self::InvalidRouting { sweep_id, reason } => {
                write!(f, "invalid compute_routing in sweep '{sweep_id}': {reason}")
            }
            Self::InvalidRetention { sweep_id, reason } => {
                write!(f, "invalid field_retention in sweep '{sweep_id}': {reason}")
            }
            Self::InvalidAdaptiveBisection { sweep_id, reason } => {
                write!(
                    f,
                    "invalid adaptive_bisection in sweep '{sweep_id}': {reason}"
                )
            }
            Self::EmptyChildren { sweep_id } => {
                write!(
                    f,
                    "sweep '{sweep_id}' has no enabled executable child stages"
                )
            }
            Self::DuplicateIdentifier {
                sweep_id,
                identifier,
            } => write!(
                f,
                "duplicate identifier '{identifier}' in sweep '{sweep_id}'"
            ),
        }
    }
}

impl std::error::Error for SweepPlanError {}

/// Single expanded parameter combination in declared scan order.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ExpandedSweepCase {
    pub case_index: u32,
    pub case_id: String,
    pub axis_values_si: BTreeMap<String, f64>,
    pub tuple_indices: Vec<usize>,
}

/// Concrete stage node in the expanded execution DAG.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SweepDagStageNode {
    pub node_id: String,
    pub case_index: u32,
    pub case_id: String,
    pub stage_id: String,
    pub stage_kind: StudyPrimitiveStageKind,
    pub predecessors: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub route_target: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frequency_band: Option<SweepFrequencyBand>,
}

/// Half-open indices into the original, ordered frequency grid.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct SweepFrequencyBand {
    pub start_index: usize,
    pub end_index_exclusive: usize,
    pub total_count: usize,
}

/// Complete lowered execution DAG and concurrency bounds for a `SweepLoopNode`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ExpandedSweepDag {
    pub sweep_id: String,
    pub invalidation_scope: SweepInvalidationScope,
    pub state_policy: SweepStatePolicy,
    pub cases: Vec<ExpandedSweepCase>,
    pub dag_nodes: Vec<SweepDagStageNode>,
    pub effective_max_parallelism: usize,
    pub clamping_reason: Option<String>,
}

impl ExpandedSweepDag {
    /// Return the direct predecessor DAG node IDs for `node_id`.
    pub fn predecessors_of(&self, node_id: &str) -> Vec<&str> {
        self.dag_nodes
            .iter()
            .find(|node| node.node_id == node_id)
            .map(|node| node.predecessors.iter().map(String::as_str).collect())
            .unwrap_or_default()
    }
}

/// Classify a `SweepLoopNode` (and all nested child sweeps up to depth 4) into
/// one of the three deterministic invalidation levels (`SpectralOnly`,
/// `EquilibriumFixedMesh`, `GeometryAndMesh`). Fails closed on unknown or
/// malformed target paths and on nesting depth > 4.
pub fn classify_sweep_invalidation_scope(
    loop_node: &SweepLoopNode,
) -> Result<SweepInvalidationScope, SweepPlanError> {
    classify_recursive(loop_node, 1)
}

fn classify_recursive(
    loop_node: &SweepLoopNode,
    depth: usize,
) -> Result<SweepInvalidationScope, SweepPlanError> {
    if depth > MAX_SWEEP_NESTING_DEPTH {
        return Err(SweepPlanError::MaxNestingDepthExceeded {
            sweep_id: loop_node.id.clone(),
            max_depth: MAX_SWEEP_NESTING_DEPTH,
        });
    }
    if loop_node.axes.is_empty() {
        return Err(SweepPlanError::InvalidAxis {
            sweep_id: loop_node.id.clone(),
            axis_name: String::new(),
            reason: "sweep must declare at least one axis".to_string(),
        });
    }

    let mut scope = SweepInvalidationScope::SpectralOnly;
    for axis in &loop_node.axes {
        let axis_scope = classify_target_path(&axis.name, &axis.target_path)?;
        scope = scope.max_severity(axis_scope);
    }

    classify_child_nodes(&loop_node.children, depth, &mut scope)?;
    Ok(scope)
}

fn classify_child_nodes(
    nodes: &[StudyPipelineNode],
    current_depth: usize,
    scope: &mut SweepInvalidationScope,
) -> Result<(), SweepPlanError> {
    for node in nodes {
        match node {
            StudyPipelineNode::Sweep(child) => {
                let child_depth = current_depth + 1;
                if child_depth > MAX_SWEEP_NESTING_DEPTH {
                    return Err(SweepPlanError::MaxNestingDepthExceeded {
                        sweep_id: child.id.clone(),
                        max_depth: MAX_SWEEP_NESTING_DEPTH,
                    });
                }
                if child.enabled {
                    let child_scope = classify_recursive(child, child_depth)?;
                    *scope = scope.max_severity(child_scope);
                }
            }
            StudyPipelineNode::Group(group) => {
                if group.enabled {
                    classify_child_nodes(&group.children, current_depth, scope)?;
                }
            }
            StudyPipelineNode::Primitive(_) | StudyPipelineNode::Macro(_) => {}
        }
    }
    Ok(())
}

fn strip_index_suffix(segment: &str) -> Result<&str, &'static str> {
    if let Some(bracket_pos) = segment.find('[') {
        if !segment.ends_with(']') {
            return Err("unclosed bracket expression in target_path segment");
        }
        let base = &segment[..bracket_pos];
        let inner = &segment[bracket_pos + 1..segment.len() - 1];
        if base.is_empty() || inner.is_empty() || inner.contains('[') || inner.contains(']') {
            return Err("malformed bracket index in target_path segment");
        }
        Ok(base)
    } else if segment.contains(']') {
        Err("unexpected ']' in target_path segment")
    } else {
        Ok(segment)
    }
}

fn classify_target_path(
    axis_name: &str,
    target_path: &str,
) -> Result<SweepInvalidationScope, SweepPlanError> {
    let trimmed = target_path.trim();
    if trimmed.is_empty() {
        return Err(SweepPlanError::InvalidTargetPath {
            axis_name: axis_name.to_string(),
            target_path: target_path.to_string(),
            reason: "target_path must not be empty".to_string(),
        });
    }
    if trimmed.chars().any(char::is_whitespace) {
        return Err(SweepPlanError::InvalidTargetPath {
            axis_name: axis_name.to_string(),
            target_path: target_path.to_string(),
            reason: "target_path must not contain whitespace".to_string(),
        });
    }

    let raw_segments: Vec<&str> = trimmed.split('.').collect();
    if raw_segments.iter().any(|seg| seg.is_empty()) {
        return Err(SweepPlanError::InvalidTargetPath {
            axis_name: axis_name.to_string(),
            target_path: target_path.to_string(),
            reason: "target_path contains empty path segment".to_string(),
        });
    }

    let mut base = Vec::with_capacity(raw_segments.len());
    for seg in &raw_segments {
        let stripped = strip_index_suffix(seg).map_err(|reason| {
            SweepPlanError::InvalidTargetPath {
                axis_name: axis_name.to_string(),
                target_path: target_path.to_string(),
                reason: reason.to_string(),
            }
        })?;
        base.push(stripped);
    }

    // 1. SpectralOnly: spectral/drive-only mutations
    let is_spectral_only = base[0] == "k_sampling"
        || (base[0] == "eigen"
            && base.len() >= 2
            && (base[1].starts_with("k_")
                || base[1] == "k_sampling"
                || base[1] == "frequency_hz"))
        || (base[0] == "frequency_hz" && base.len() == 1)
        || (base[0] == "drive"
            && base.len() >= 2
            && (base[1].starts_with("frequency") || base[1].starts_with("rf_drive_amplitude")))
        || base[0] == "rf_drive_amplitude"
        || base[0] == "small_signal_excitation"
        || (base[0] == "frequency_response"
            && base.len() >= 2
            && (base[1].starts_with("frequency") || base[1] == "drive"));

    if is_spectral_only {
        return Ok(SweepInvalidationScope::SpectralOnly);
    }

    // 2. GeometryAndMesh: geometry/CAD, object shape/transform, region bounds, mesh sizing
    let is_geometry_and_mesh = (base[0] == "geometry" && base.len() >= 2)
        || (base[0] == "mesh" && base.len() >= 2)
        || (base[0] == "objects"
            && base.len() >= 3
            && (base[2].starts_with("size")
                || base[2].starts_with("radius")
                || base[2].starts_with("thickness")
                || base[2].starts_with("transform")))
        || (base[0] == "regions" && base.len() >= 3 && base[2].starts_with("bounds"));

    if is_geometry_and_mesh {
        return Ok(SweepInvalidationScope::GeometryAndMesh);
    }

    // 3. EquilibriumFixedMesh: static fields, material constants, DMI, anisotropy, currents, temperature
    let is_equilibrium_fixed_mesh = (base[0] == "interactions"
        && base.len() >= 3
        && matches!(base[1], "zeeman" | "dmi" | "anisotropy" | "exchange"))
        || (base[0] == "zeeman" && base.len() >= 2)
        || ((base[0] == "material" || base[0] == "materials") && base.len() >= 2)
        || (base[0] == "objects" && base.len() >= 4 && base[2] == "material")
        || (base[0] == "dmi" && base.len() >= 2)
        || (base[0] == "anisotropy" && base.len() >= 2)
        || base[0].starts_with("current_density")
        || base[0].starts_with("temperature")
        || base[0].starts_with("b_ext")
        || base[0].starts_with("h_ext");

    if is_equilibrium_fixed_mesh {
        return Ok(SweepInvalidationScope::EquilibriumFixedMesh);
    }

    // Fail closed for unrecognized target paths
    Err(SweepPlanError::InvalidTargetPath {
        axis_name: axis_name.to_string(),
        target_path: target_path.to_string(),
        reason: "unrecognized sweep target_path; cannot determine invalidation scope safely"
            .to_string(),
    })
}

/// Validate a `SweepLoopNode` tree and expand it into a deterministic execution
/// DAG with exact inter-case causality edges and legal parallelism bounds.
pub fn expand_sweep_execution_dag(
    loop_node: &SweepLoopNode,
) -> Result<ExpandedSweepDag, SweepPlanError> {
    expand_sweep_execution_dag_with_frequency_band_limit(loop_node, None)
}

/// Expand a sweep, optionally limiting frequencies per independent spectral task.
/// The limit applies only to frequency-response consumers after a pipelined prefix.
pub fn expand_sweep_execution_dag_with_frequency_band_limit(
    loop_node: &SweepLoopNode,
    frequency_band_limit: Option<usize>,
) -> Result<ExpandedSweepDag, SweepPlanError> {
    expand_sweep_execution_dag_for_pool(loop_node, frequency_band_limit, usize::MAX, false)
}

/// Bound the fan-out of a banded response before constructing all its shards.
/// A pilot retains every coordinate for validation and sizing, but materializes
/// tasks for the first visit only. The pool still validates its final selection.
pub fn expand_sweep_execution_dag_for_pool(
    loop_node: &SweepLoopNode,
    frequency_band_limit: Option<usize>,
    max_banded_tasks: usize,
    pilot_only: bool,
) -> Result<ExpandedSweepDag, SweepPlanError> {
    if frequency_band_limit == Some(0) {
        return Err(SweepPlanError::InvalidPolicy {
            sweep_id: loop_node.id.clone(),
            reason: "frequency band limit must be positive".to_string(),
        });
    }
    let invalidation_scope = classify_sweep_invalidation_scope(loop_node)?;

    let mut seen_node_ids = BTreeSet::new();
    let mut seen_axis_names = BTreeSet::new();
    let total_cases =
        validate_tree_and_count_cases(loop_node, 1, &mut seen_node_ids, &mut seen_axis_names)?;
    if total_cases > MAX_SWEEP_TOTAL_CASES {
        return Err(SweepPlanError::CaseLimitExceeded {
            sweep_id: loop_node.id.clone(),
            total_cases,
            max_cases: MAX_SWEEP_TOTAL_CASES,
        });
    }

    let mut cases = Vec::with_capacity(total_cases);
    let mut dag_nodes = Vec::new();
    let mut next_case_index = 0_u32;
    let empty_prefix_indices: Vec<usize> = Vec::new();
    let empty_prefix_coords: BTreeMap<String, f64> = BTreeMap::new();
    let empty_entry_preds: Vec<String> = Vec::new();

    let level = expand_level(
        loop_node,
        &empty_prefix_indices,
        &empty_prefix_coords,
        &empty_entry_preds,
        loop_node.compute_routing.as_ref(),
        SweepExpansion {
            frequency_band_limit,
            max_banded_tasks,
            pilot_only,
        },
        false,
        &mut next_case_index,
        &mut cases,
        &mut dag_nodes,
    )?;

    let max_workers_cap = effective_max_workers_cap(loop_node);
    let (effective_max_parallelism, clamping_reason) = if level.is_pure_serial {
        (1, Some(PURE_CONTINUATION_CLAMPING_REASON.to_string()))
    } else if let Some(cap) = max_workers_cap {
        let cap_usize = cap as usize;
        if cap_usize < level.natural_parallelism {
            (cap_usize, Some(format!("compute_routing_max_workers:{cap}")))
        } else {
            (level.natural_parallelism, None)
        }
    } else {
        (level.natural_parallelism, None)
    };

    Ok(ExpandedSweepDag {
        sweep_id: loop_node.id.clone(),
        invalidation_scope,
        state_policy: loop_node.state_policy.clone(),
        cases,
        dag_nodes,
        effective_max_parallelism,
        clamping_reason,
    })
}

fn effective_max_workers_cap(loop_node: &SweepLoopNode) -> Option<u32> {
    let mut cap = loop_node.compute_routing.as_ref().and_then(|r| r.max_workers);
    fn visit_children(nodes: &[StudyPipelineNode], cap: &mut Option<u32>) {
        for node in nodes {
            match node {
                StudyPipelineNode::Sweep(child) if child.enabled => {
                    if let Some(child_cap) = effective_max_workers_cap(child) {
                        *cap = Some(cap.map_or(child_cap, |c| c.min(child_cap)));
                    }
                }
                StudyPipelineNode::Group(group) if group.enabled => {
                    visit_children(&group.children, cap);
                }
                _ => {}
            }
        }
    }
    visit_children(&loop_node.children, &mut cap);
    cap
}

enum DirectBodyItem<'a> {
    Stage(&'a PrimitiveStageNode),
    NestedSweep(&'a SweepLoopNode),
}

fn collect_direct_children<'a>(
    sweep_id: &str,
    nodes: &'a [StudyPipelineNode],
    all_primitives: &mut Vec<&'a PrimitiveStageNode>,
    body_items: &mut Vec<DirectBodyItem<'a>>,
    seen_node_ids: &mut BTreeSet<String>,
) -> Result<(), SweepPlanError> {
    for node in nodes {
        match node {
            StudyPipelineNode::Primitive(stage) => {
                if stage.id.trim().is_empty()
                    || stage.id != stage.id.trim()
                    || stage.id.contains("::")
                {
                    return Err(SweepPlanError::InvalidPolicy {
                        sweep_id: sweep_id.to_string(),
                        reason: format!(
                            "child stage id '{}' must be non-empty, trimmed, and must not contain '::'",
                            stage.id
                        ),
                    });
                }
                if !seen_node_ids.insert(stage.id.clone()) {
                    return Err(SweepPlanError::DuplicateIdentifier {
                        sweep_id: sweep_id.to_string(),
                        identifier: stage.id.clone(),
                    });
                }
                if stage.enabled {
                    all_primitives.push(stage);
                    if !stage.stage_kind.is_pipeline_input_configuration() {
                        body_items.push(DirectBodyItem::Stage(stage));
                    }
                }
            }
            StudyPipelineNode::Macro(macro_node) => {
                if !seen_node_ids.insert(macro_node.id.clone()) {
                    return Err(SweepPlanError::DuplicateIdentifier {
                        sweep_id: sweep_id.to_string(),
                        identifier: macro_node.id.clone(),
                    });
                }
                if macro_node.enabled {
                    return Err(SweepPlanError::InvalidPolicy {
                        sweep_id: sweep_id.to_string(),
                        reason: format!(
                            "legacy macro stage '{}' cannot be expanded inside SweepLoopNode",
                            macro_node.id
                        ),
                    });
                }
            }
            StudyPipelineNode::Group(group) => {
                if !seen_node_ids.insert(group.id.clone()) {
                    return Err(SweepPlanError::DuplicateIdentifier {
                        sweep_id: sweep_id.to_string(),
                        identifier: group.id.clone(),
                    });
                }
                if group.enabled {
                    collect_direct_children(
                        sweep_id,
                        &group.children,
                        all_primitives,
                        body_items,
                        seen_node_ids,
                    )?;
                }
            }
            StudyPipelineNode::Sweep(child_sweep) => {
                if child_sweep.enabled {
                    body_items.push(DirectBodyItem::NestedSweep(child_sweep));
                } else if !seen_node_ids.insert(child_sweep.id.clone()) {
                    return Err(SweepPlanError::DuplicateIdentifier {
                        sweep_id: sweep_id.to_string(),
                        identifier: child_sweep.id.clone(),
                    });
                }
            }
        }
    }
    Ok(())
}

fn validate_tree_and_count_cases(
    loop_node: &SweepLoopNode,
    depth: usize,
    seen_node_ids: &mut BTreeSet<String>,
    seen_axis_names: &mut BTreeSet<String>,
) -> Result<usize, SweepPlanError> {
    if depth > MAX_SWEEP_NESTING_DEPTH {
        return Err(SweepPlanError::MaxNestingDepthExceeded {
            sweep_id: loop_node.id.clone(),
            max_depth: MAX_SWEEP_NESTING_DEPTH,
        });
    }
    if loop_node.id.is_empty()
        || !loop_node
            .id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return Err(SweepPlanError::InvalidPolicy {
            sweep_id: loop_node.id.clone(),
            reason: "sweep id must be non-empty and match [a-zA-Z0-9_-]+".to_string(),
        });
    }
    if !seen_node_ids.insert(loop_node.id.clone()) {
        return Err(SweepPlanError::DuplicateIdentifier {
            sweep_id: loop_node.id.clone(),
            identifier: loop_node.id.clone(),
        });
    }

    if loop_node.axes.is_empty() {
        return Err(SweepPlanError::InvalidAxis {
            sweep_id: loop_node.id.clone(),
            axis_name: String::new(),
            reason: "sweep must declare at least one axis".to_string(),
        });
    }

    for axis in &loop_node.axes {
        axis.validate().map_err(|reason| SweepPlanError::InvalidAxis {
            sweep_id: loop_node.id.clone(),
            axis_name: axis.name.clone(),
            reason,
        })?;
        if !seen_axis_names.insert(axis.name.clone()) {
            return Err(SweepPlanError::DuplicateIdentifier {
                sweep_id: loop_node.id.clone(),
                identifier: axis.name.clone(),
            });
        }
    }

    let local_cases = match loop_node.combinator {
        SweepCombinator::Product => {
            let mut total = 1_usize;
            for axis in &loop_node.axes {
                total = total.checked_mul(axis.values_si.len()).ok_or_else(|| {
                    SweepPlanError::CaseLimitExceeded {
                        sweep_id: loop_node.id.clone(),
                        total_cases: usize::MAX,
                        max_cases: MAX_SWEEP_TOTAL_CASES,
                    }
                })?;
                if total > MAX_SWEEP_TOTAL_CASES {
                    return Err(SweepPlanError::CaseLimitExceeded {
                        sweep_id: loop_node.id.clone(),
                        total_cases: total,
                        max_cases: MAX_SWEEP_TOTAL_CASES,
                    });
                }
            }
            total
        }
        SweepCombinator::Zip => {
            let expected = loop_node.axes[0].values_si.len();
            for axis in &loop_node.axes[1..] {
                if axis.values_si.len() != expected {
                    return Err(SweepPlanError::CombinatorLengthMismatch {
                        sweep_id: loop_node.id.clone(),
                        expected,
                        found: axis.values_si.len(),
                        axis_name: axis.name.clone(),
                    });
                }
            }
            if expected > MAX_SWEEP_TOTAL_CASES {
                return Err(SweepPlanError::CaseLimitExceeded {
                    sweep_id: loop_node.id.clone(),
                    total_cases: expected,
                    max_cases: MAX_SWEEP_TOTAL_CASES,
                });
            }
            expected
        }
    };

    loop_node
        .field_retention
        .validate()
        .map_err(|reason| SweepPlanError::InvalidRetention {
            sweep_id: loop_node.id.clone(),
            reason,
        })?;
    if let Some(bisection) = &loop_node.adaptive_bisection {
        bisection
            .validate()
            .map_err(|reason| SweepPlanError::InvalidAdaptiveBisection {
                sweep_id: loop_node.id.clone(),
                reason,
            })?;
    }
    if let Some(routing) = &loop_node.compute_routing {
        routing
            .validate()
            .map_err(|reason| SweepPlanError::InvalidRouting {
                sweep_id: loop_node.id.clone(),
                reason,
            })?;
    }

    let mut all_primitives = Vec::new();
    let mut body_items = Vec::new();
    collect_direct_children(
        &loop_node.id,
        &loop_node.children,
        &mut all_primitives,
        &mut body_items,
        seen_node_ids,
    )?;
    if body_items.is_empty() {
        return Err(SweepPlanError::EmptyChildren {
            sweep_id: loop_node.id.clone(),
        });
    }

    let direct_stages: Vec<&PrimitiveStageNode> = body_items
        .iter()
        .filter_map(|item| match item {
            DirectBodyItem::Stage(stage) => Some(*stage),
            DirectBodyItem::NestedSweep(_) => None,
        })
        .collect();
    let nested_sweeps: Vec<&SweepLoopNode> = body_items
        .iter()
        .filter_map(|item| match item {
            DirectBodyItem::NestedSweep(sweep) => Some(*sweep),
            DirectBodyItem::Stage(_) => None,
        })
        .collect();

    if nested_sweeps.len() > 1 {
        return Err(SweepPlanError::InvalidPolicy {
            sweep_id: loop_node.id.clone(),
            reason: "multiple sibling nested SweepLoopNode children inside a single loop are not supported".to_string(),
        });
    }
    if !nested_sweeps.is_empty() && !direct_stages.is_empty() {
        return Err(SweepPlanError::InvalidPolicy {
            sweep_id: loop_node.id.clone(),
            reason: "cannot mix direct executable stages with a nested SweepLoopNode child in the same loop body".to_string(),
        });
    }

    // Policy-specific validation
    match &loop_node.state_policy {
        SweepStatePolicy::Independent { seed } => {
            seed.validate().map_err(|reason| SweepPlanError::InvalidPolicy {
                sweep_id: loop_node.id.clone(),
                reason,
            })?;
            for stage in &all_primitives {
                if let Some(detail) = stage_explicitly_requests_inter_case_continuation(stage) {
                    return Err(SweepPlanError::InvalidPolicy {
                        sweep_id: loop_node.id.clone(),
                        reason: format!(
                            "independent state_policy conflicts with child stage '{}' which explicitly requests inter-case continuation ({detail})",
                            stage.id
                        ),
                    });
                }
            }
        }
        SweepStatePolicy::Continuation {
            carry_ports,
            rollback_supervisor,
        } => {
            if let Some(supervisor) = rollback_supervisor {
                let mut errs = Vec::new();
                supervisor.validate("state_policy.rollback_supervisor", &mut errs);
                if !errs.is_empty() {
                    return Err(SweepPlanError::InvalidPolicy {
                        sweep_id: loop_node.id.clone(),
                        reason: errs.join("; "),
                    });
                }
            }
            if !nested_sweeps.is_empty() && !carry_ports.is_empty() {
                return Err(SweepPlanError::InvalidPolicy {
                    sweep_id: loop_node.id.clone(),
                    reason: "continuation loop wrapping a nested SweepLoopNode cannot declare explicit carry_ports; declare carry_ports on the inner loop owning direct stages".to_string(),
                });
            }
            let direct_stage_ids: BTreeSet<&str> =
                direct_stages.iter().map(|s| s.id.as_str()).collect();
            for rule in carry_ports {
                rule.validate().map_err(|reason| SweepPlanError::InvalidPolicy {
                    sweep_id: loop_node.id.clone(),
                    reason,
                })?;
                if !direct_stage_ids.contains(rule.from_stage_id.as_str())
                    || !direct_stage_ids.contains(rule.to_stage_id.as_str())
                {
                    return Err(SweepPlanError::InvalidPolicy {
                        sweep_id: loop_node.id.clone(),
                        reason: format!(
                            "carry_port '{}::{} -> {}::{}' references unknown direct child stage",
                            rule.from_stage_id, rule.from_port, rule.to_stage_id, rule.to_port
                        ),
                    });
                }
            }
        }
        SweepStatePolicy::PipelinedContinuation {
            carry_ports,
            rollback_supervisor,
            sequential_prefix_until_stage_id,
        } => {
            if !nested_sweeps.is_empty() {
                return Err(SweepPlanError::InvalidPolicy {
                    sweep_id: loop_node.id.clone(),
                    reason: "pipelined_continuation requires direct child stages without nested sweep containers".to_string(),
                });
            }
            if let Some(supervisor) = rollback_supervisor {
                let mut errs = Vec::new();
                supervisor.validate("state_policy.rollback_supervisor", &mut errs);
                if !errs.is_empty() {
                    return Err(SweepPlanError::InvalidPolicy {
                        sweep_id: loop_node.id.clone(),
                        reason: errs.join("; "),
                    });
                }
            }
            let prefix_idx = direct_stages
                .iter()
                .position(|stage| stage.id == *sequential_prefix_until_stage_id)
                .ok_or_else(|| SweepPlanError::InvalidPolicy {
                    sweep_id: loop_node.id.clone(),
                    reason: format!(
                        "pipelined_continuation sequential_prefix_until_stage_id '{sequential_prefix_until_stage_id}' does not match any enabled executable child stage"
                    ),
                })?;
            let downstream = &direct_stages[prefix_idx + 1..];
            if downstream.is_empty() {
                return Err(SweepPlanError::InvalidPolicy {
                    sweep_id: loop_node.id.clone(),
                    reason: "pipelined_continuation requires at least one downstream stateless spectral consumer stage after sequential_prefix_until_stage_id".to_string(),
                });
            }
            for consumer in downstream {
                if !is_stateless_spectral_consumer(consumer.stage_kind) {
                    return Err(SweepPlanError::InvalidPolicy {
                        sweep_id: loop_node.id.clone(),
                        reason: format!(
                            "pipelined_continuation downstream stage '{}' ({:?}) is not a stateless spectral consumer (eigenmodes or frequency_response)",
                            consumer.id, consumer.stage_kind
                        ),
                    });
                }
                if let Some(detail) = stage_explicitly_requests_inter_case_continuation(consumer) {
                    return Err(SweepPlanError::InvalidPolicy {
                        sweep_id: loop_node.id.clone(),
                        reason: format!(
                            "pipelined_continuation downstream stage '{}' must be stateless and cannot request inter-case continuation ({detail})",
                            consumer.id
                        ),
                    });
                }
            }
            let prefix_stage_ids: BTreeSet<&str> = direct_stages[..=prefix_idx]
                .iter()
                .map(|stage| stage.id.as_str())
                .collect();
            for rule in carry_ports {
                rule.validate().map_err(|reason| SweepPlanError::InvalidPolicy {
                    sweep_id: loop_node.id.clone(),
                    reason,
                })?;
                if !prefix_stage_ids.contains(rule.from_stage_id.as_str())
                    || !prefix_stage_ids.contains(rule.to_stage_id.as_str())
                {
                    return Err(SweepPlanError::InvalidPolicy {
                        sweep_id: loop_node.id.clone(),
                        reason: format!(
                            "pipelined_continuation carry_port '{} -> {}' must remain strictly within the sequential prefix up to '{}'",
                            rule.from_stage_id, rule.to_stage_id, sequential_prefix_until_stage_id
                        ),
                    });
                }
            }
        }
    }

    if let Some(child_sweep) = nested_sweeps.first() {
        let inner_cases =
            validate_tree_and_count_cases(child_sweep, depth + 1, seen_node_ids, seen_axis_names)?;
        let total = local_cases.checked_mul(inner_cases).ok_or_else(|| {
            SweepPlanError::CaseLimitExceeded {
                sweep_id: loop_node.id.clone(),
                total_cases: usize::MAX,
                max_cases: MAX_SWEEP_TOTAL_CASES,
            }
        })?;
        if total > MAX_SWEEP_TOTAL_CASES {
            return Err(SweepPlanError::CaseLimitExceeded {
                sweep_id: loop_node.id.clone(),
                total_cases: total,
                max_cases: MAX_SWEEP_TOTAL_CASES,
            });
        }
        Ok(total)
    } else {
        Ok(local_cases)
    }
}

fn is_stateless_spectral_consumer(kind: StudyPrimitiveStageKind) -> bool {
    matches!(
        kind,
        StudyPrimitiveStageKind::Eigenmodes | StudyPrimitiveStageKind::FrequencyResponse
    )
}

fn is_continuation_marker_str(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "previous_step_equilibrium"
            | "previous_case"
            | "previous_case_equilibrium"
            | "continuation"
            | "explicit_continuation"
            | "carry_previous_case"
    )
}

fn is_non_empty_carry_value(val: &Value) -> bool {
    match val {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::String(s) => !s.trim().is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(map) => !map.is_empty(),
        Value::Number(_) => true,
    }
}

/// Detect whether a child stage explicitly requests inter-case continuation or
/// `previous_step_equilibrium` in its payload (fail-closed guard for
/// `SweepStatePolicy::Independent` and downstream `PipelinedContinuation` consumers).
fn stage_explicitly_requests_inter_case_continuation(
    stage: &PrimitiveStageNode,
) -> Option<String> {
    const STATE_KEYS: &[&str] = &[
        "initial_state",
        "initial_state_source",
        "equilibrium_source",
        "eigen_equilibrium_source",
        "frequency_equilibrium_source",
        "state_source",
    ];
    for key in STATE_KEYS {
        if let Some(val) = stage.payload.get(*key) {
            match val {
                Value::String(s) if is_continuation_marker_str(s) => {
                    return Some(format!("{key}={s}"));
                }
                Value::Object(obj) => {
                    for subkey in ["kind", "source", "mode"] {
                        if let Some(s) = obj.get(subkey).and_then(Value::as_str) {
                            if is_continuation_marker_str(s) {
                                return Some(format!("{key}.{subkey}={s}"));
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }

    for carry_key in ["carry_from_port", "carry_port"] {
        if let Some(val) = stage.payload.get(carry_key) {
            if is_non_empty_carry_value(val) {
                return Some(format!("{carry_key} explicitly requests inter-case carry"));
            }
        }
    }

    for bool_key in [
        "carry_state_from_previous_case",
        "continuation_from_previous_case",
    ] {
        if stage
            .payload
            .get(bool_key)
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            return Some(format!("{bool_key}=true"));
        }
    }

    if let Some(Value::Array(ports)) = stage.payload.get("carry_ports") {
        if !ports.is_empty() {
            return Some("carry_ports is non-empty".to_string());
        }
    }

    if let Some(Value::Array(inputs)) = stage.payload.get("inputs") {
        for (idx, input) in inputs.iter().enumerate() {
            if let Some(obj) = input.as_object() {
                for carry_key in ["carry_from_port", "carry_port"] {
                    if let Some(val) = obj.get(carry_key) {
                        if is_non_empty_carry_value(val) {
                            return Some(format!(
                                "inputs[{idx}].{carry_key} explicitly requests inter-case carry"
                            ));
                        }
                    }
                }
                if let Some(s) = obj.get("kind").and_then(Value::as_str) {
                    if is_continuation_marker_str(s) {
                        return Some(format!("inputs[{idx}].kind={s}"));
                    }
                }
                if let Some(src) = obj.get("source") {
                    if let Some(s) = src.as_str() {
                        if is_continuation_marker_str(s) {
                            return Some(format!("inputs[{idx}].source={s}"));
                        }
                    }
                    if let Some(s) = src.get("kind").and_then(Value::as_str) {
                        if is_continuation_marker_str(s) {
                            return Some(format!("inputs[{idx}].source.kind={s}"));
                        }
                    }
                }
            }
        }
    }

    None
}

struct LevelExpansionResult {
    terminal_node_ids: Vec<String>,
    natural_parallelism: usize,
    is_pure_serial: bool,
}

fn expand_local_tuples(loop_node: &SweepLoopNode) -> Vec<(Vec<usize>, Vec<(String, f64)>)> {
    match loop_node.combinator {
        SweepCombinator::Zip => {
            let count = loop_node.axes[0].values_si.len();
            (0..count)
                .map(|i| {
                    let coords = loop_node
                        .axes
                        .iter()
                        .map(|axis| (axis.name.clone(), axis.values_si[i]))
                        .collect();
                    (vec![i], coords)
                })
                .collect()
        }
        SweepCombinator::Product => {
            let mut tuples: Vec<(Vec<usize>, Vec<(String, f64)>)> = vec![(Vec::new(), Vec::new())];
            for axis in &loop_node.axes {
                let mut next = Vec::with_capacity(tuples.len() * axis.values_si.len());
                for (indices, coords) in &tuples {
                    for (idx, &val) in axis.values_si.iter().enumerate() {
                        let mut new_indices = indices.clone();
                        new_indices.push(idx);
                        let mut new_coords = coords.clone();
                        new_coords.push((axis.name.clone(), val));
                        next.push((new_indices, new_coords));
                    }
                }
                tuples = next;
            }
            tuples
        }
    }
}

fn format_case_id(tuple_indices: &[usize]) -> String {
    let joined = tuple_indices
        .iter()
        .map(|i| format!("{i:04}"))
        .collect::<Vec<_>>()
        .join("_");
    format!("case_{joined}")
}

fn resolve_route_target(
    routing: Option<&SweepComputeRoutingSpec>,
    stage_kind: StudyPrimitiveStageKind,
) -> Option<String> {
    let routing = routing?;
    let kind_name = serde_json::to_value(stage_kind)
        .ok()
        .and_then(|v| v.as_str().map(str::to_string));
    if let Some(name) = kind_name {
        if let Some(target) = routing.stage_kind_routes.get(&name) {
            return Some(target.clone());
        }
    }
    Some(routing.default.clone())
}

fn push_unique(list: &mut Vec<String>, item: String) {
    if !list.contains(&item) {
        list.push(item);
    }
}

fn frequency_axis_target(path: &str) -> bool {
    let segments: Vec<_> = path
        .trim()
        .split('.')
        .map(|part| part.split('[').next().unwrap_or(part))
        .collect();
    matches!(segments.as_slice(), ["frequency_hz"])
        || matches!(segments.as_slice(), ["eigen", field, ..] if *field == "frequency_hz")
        || matches!(segments.as_slice(), ["drive", field, ..] if field.starts_with("frequency"))
        || matches!(segments.as_slice(), ["frequency_response", field, ..] if field.starts_with("frequency") || *field == "drive")
}

fn frequency_values(payload: &BTreeMap<String, Value>) -> Result<Option<Vec<f64>>, String> {
    fn number(value: &Value) -> Result<f64, String> {
        let parsed = match value {
            Value::Number(number) => number.as_f64(),
            Value::String(text) => text.trim().parse::<f64>().ok(),
            _ => None,
        };
        parsed
            .filter(|value| value.is_finite() && *value > 0.0)
            .ok_or_else(|| "frequency_values_hz must contain positive finite numbers".to_string())
    }

    match payload.get("frequency_values_hz") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) if text.trim().is_empty() => Ok(None),
        Some(Value::String(text)) => text
            .split(',')
            .map(|part| number(&Value::String(part.trim().to_string())))
            .collect::<Result<Vec<_>, _>>()
            .map(Some),
        Some(Value::Array(values)) if values.is_empty() => {
            Err("frequency_values_hz must not be empty".to_string())
        }
        Some(Value::Array(values)) => values
            .iter()
            .map(number)
            .collect::<Result<Vec<_>, _>>()
            .map(Some),
        Some(value) => number(value).map(|value| Some(vec![value])),
    }
}

/// Return a copy of the stage payload with its frequency grid restricted to a band.
/// The indices refer to the authored grid, not a resampled or interpolated grid.
pub fn slice_sweep_frequency_band(
    payload: &BTreeMap<String, Value>,
    band: &SweepFrequencyBand,
) -> Result<BTreeMap<String, Value>, String> {
    let frequencies = frequency_values(payload)?
        .ok_or_else(|| "frequency_values_hz is required to slice a band".to_string())?;
    if frequencies.len() != band.total_count
        || band.start_index >= band.end_index_exclusive
        || band.end_index_exclusive > band.total_count
    {
        return Err("frequency band does not match the authored grid".to_string());
    }
    let mut sliced = payload.clone();
    sliced.insert(
        "frequency_values_hz".to_string(),
        serde_json::to_value(&frequencies[band.start_index..band.end_index_exclusive])
            .map_err(|error| error.to_string())?,
    );
    Ok(sliced)
}

#[derive(Clone, Copy)]
struct SweepExpansion {
    frequency_band_limit: Option<usize>,
    max_banded_tasks: usize,
    pilot_only: bool,
}

fn frequency_bands(
    stage: &PrimitiveStageNode,
    expansion: SweepExpansion,
) -> Result<Option<Vec<SweepFrequencyBand>>, String> {
    // Axis substitutions are applied during materialization. A grid containing
    // an expression cannot be partitioned safely before that substitution.
    let has_expression = match stage.payload.get("frequency_values_hz") {
        Some(Value::String(text)) => text.contains("$sw."),
        Some(Value::Array(values)) => values
            .iter()
            .any(|value| value.as_str().is_some_and(|text| text.contains("$sw."))),
        _ => false,
    };
    if has_expression {
        return Ok(None);
    }
    let Some(frequencies) = frequency_values(&stage.payload)? else {
        return Ok(None);
    };
    let limit = if stage
        .payload
        .get("frequency_solver_method")
        .and_then(Value::as_str)
        == Some("lagrange_direct_fp32")
    {
        1
    } else {
        MAX_SWEEP_FREQUENCY_BAND_SIZE.min(expansion.frequency_band_limit.unwrap_or(usize::MAX))
    };
    let total_count = frequencies.len();
    let band_count = (total_count - 1) / limit + 1;
    if band_count > expansion.max_banded_tasks {
        return Err(format!(
            "{band_count} frequency bands exceed the pool limit of {} tasks",
            expansion.max_banded_tasks
        ));
    }
    let base_size = total_count / band_count;
    let extra = total_count % band_count;
    let mut start_index = 0;
    let mut bands = Vec::with_capacity(band_count);
    for band_index in 0..band_count {
        let end_index_exclusive = start_index + base_size + if band_index < extra { 1 } else { 0 };
        bands.push(SweepFrequencyBand {
            start_index,
            end_index_exclusive,
            total_count,
        });
        start_index = end_index_exclusive;
    }
    Ok(Some(bands))
}

fn frequency_band_node_id(case_id: &str, stage_id: &str, band: &SweepFrequencyBand) -> String {
    let legacy_id = format!("{case_id}::{stage_id}");
    if band.start_index == 0
        && band.end_index_exclusive == band.total_count
        && legacy_id.len() <= 128
        && !legacy_id.contains("..")
        && !legacy_id.ends_with(':')
        && legacy_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b':'))
    {
        return legacy_id;
    }
    let identity = format!(
        "{case_id}::{stage_id}::{}..{}",
        band.start_index, band.end_index_exclusive
    );
    format!("band_{:x}", Sha256::digest(identity.as_bytes()))
}

#[allow(clippy::too_many_arguments)]
fn expand_level(
    loop_node: &SweepLoopNode,
    prefix_indices: &[usize],
    prefix_coords: &BTreeMap<String, f64>,
    entry_predecessors: &[String],
    inherited_routing: Option<&SweepComputeRoutingSpec>,
    expansion: SweepExpansion,
    inherited_frequency_axis: bool,
    next_case_index: &mut u32,
    cases: &mut Vec<ExpandedSweepCase>,
    dag_nodes: &mut Vec<SweepDagStageNode>,
) -> Result<LevelExpansionResult, SweepPlanError> {
    let active_routing = loop_node.compute_routing.as_ref().or(inherited_routing);
    let frequency_axis = inherited_frequency_axis
        || loop_node
            .axes
            .iter()
            .any(|axis| frequency_axis_target(&axis.target_path));
    let local_tuples = expand_local_tuples(loop_node);

    let mut unused_primitives = Vec::new();
    let mut body_items = Vec::new();
    let mut dummy_ids = BTreeSet::new();
    collect_direct_children(
        &loop_node.id,
        &loop_node.children,
        &mut unused_primitives,
        &mut body_items,
        &mut dummy_ids,
    )?;

    let nested_sweep = body_items.iter().find_map(|item| match item {
        DirectBodyItem::NestedSweep(child) => Some(*child),
        DirectBodyItem::Stage(_) => None,
    });

    if let Some(child_sweep) = nested_sweep {
        let mut all_terminals = Vec::new();
        let mut prev_outer_terminals: Vec<String> = entry_predecessors.to_vec();
        let mut inner_parallelism = 1_usize;
        let mut inner_pure_serial = true;

        for (outer_idx, (local_idx_vec, local_coords)) in local_tuples.iter().enumerate() {
            let mut combined_indices = prefix_indices.to_vec();
            combined_indices.extend_from_slice(local_idx_vec);
            let mut combined_coords = prefix_coords.clone();
            for (k, v) in local_coords {
                combined_coords.insert(k.clone(), *v);
            }

            let cur_entry: &[String] = match &loop_node.state_policy {
                SweepStatePolicy::Independent { .. } => entry_predecessors,
                SweepStatePolicy::Continuation { .. } => {
                    if outer_idx == 0 {
                        entry_predecessors
                    } else {
                        &prev_outer_terminals
                    }
                }
                SweepStatePolicy::PipelinedContinuation { .. } => unreachable!(
                    "validated earlier that pipelined_continuation has no nested sweep"
                ),
            };

            let sub = expand_level(
                child_sweep,
                &combined_indices,
                &combined_coords,
                cur_entry,
                active_routing,
                expansion,
                frequency_axis,
                next_case_index,
                cases,
                dag_nodes,
            )?;
            inner_parallelism = sub.natural_parallelism;
            inner_pure_serial = sub.is_pure_serial;
            prev_outer_terminals = sub.terminal_node_ids.clone();
            all_terminals.extend(sub.terminal_node_ids);
        }

        let (natural_parallelism, is_pure_serial, terminal_node_ids) = match &loop_node.state_policy
        {
            SweepStatePolicy::Independent { .. } => (
                local_tuples.len().saturating_mul(inner_parallelism),
                false,
                all_terminals,
            ),
            SweepStatePolicy::Continuation { .. } => {
                (inner_parallelism, inner_pure_serial, prev_outer_terminals)
            }
            SweepStatePolicy::PipelinedContinuation { .. } => unreachable!(),
        };

        return Ok(LevelExpansionResult {
            terminal_node_ids,
            natural_parallelism,
            is_pure_serial,
        });
    }

    // Leaf sweep: only direct executable primitive stages
    let stages: Vec<&PrimitiveStageNode> = body_items
        .iter()
        .filter_map(|item| match item {
            DirectBodyItem::Stage(stage) => Some(*stage),
            DirectBodyItem::NestedSweep(_) => None,
        })
        .collect();

    let mut stage_bands = BTreeMap::new();
    if let SweepStatePolicy::PipelinedContinuation {
        sequential_prefix_until_stage_id,
        ..
    } = &loop_node.state_policy
    {
        if !frequency_axis {
            let prefix_idx = stages
                .iter()
                .position(|stage| stage.id == *sequential_prefix_until_stage_id)
                .expect("prefix stage validated");
            for stage in &stages[prefix_idx + 1..] {
                if stage.stage_kind == StudyPrimitiveStageKind::FrequencyResponse {
                    if let Some(bands) =
                        frequency_bands(stage, expansion).map_err(|reason| {
                            SweepPlanError::InvalidPolicy {
                                sweep_id: loop_node.id.clone(),
                                reason: format!(
                                    "frequency_response stage '{}': {reason}",
                                    stage.id
                                ),
                            }
                        })?
                    {
                        stage_bands.insert(stage.id.clone(), bands);
                    }
                }
            }
        }
    }

    // The limit on the number of visits alone does not bound visits × bands.
    if !stage_bands.is_empty() {
        let tasks_per_visit = stages.iter().fold(0usize, |total, stage| {
            total.saturating_add(stage_bands.get(&stage.id).map_or(1, Vec::len))
        });
        let visits = if expansion.pilot_only {
            usize::from(cases.is_empty())
        } else {
            local_tuples.len()
        };
        let tasks = dag_nodes.len().saturating_add(tasks_per_visit.saturating_mul(visits));
        if tasks > expansion.max_banded_tasks {
            return Err(SweepPlanError::InvalidPolicy {
                sweep_id: loop_node.id.clone(),
                reason: format!(
                    "Banded sweep needs {tasks} tasks, exceeding the pool limit of {}",
                    expansion.max_banded_tasks
                ),
            });
        }
    }

    let mut prev_case_id: Option<String> = None;
    let mut all_terminals = Vec::new();
    let mut last_case_terminals = Vec::new();

    for (local_i, (local_idx_vec, local_coords)) in local_tuples.iter().enumerate() {
        let mut combined_indices = prefix_indices.to_vec();
        combined_indices.extend_from_slice(local_idx_vec);
        let mut combined_coords = prefix_coords.clone();
        for (k, v) in local_coords {
            combined_coords.insert(k.clone(), *v);
        }

        let case_index = *next_case_index;
        *next_case_index += 1;
        let case_id = format_case_id(&combined_indices);

        cases.push(ExpandedSweepCase {
            case_index,
            case_id: case_id.clone(),
            axis_values_si: combined_coords,
            tuple_indices: combined_indices,
        });

        if expansion.pilot_only && case_index != 0 {
            continue;
        }
        let mut case_terminals = Vec::new();
        match &loop_node.state_policy {
            SweepStatePolicy::Independent { .. } => {
                for (stage_idx, stage) in stages.iter().enumerate() {
                    let node_id = format!("{case_id}::{}", stage.id);
                    let predecessors = if stage_idx == 0 {
                        entry_predecessors.to_vec()
                    } else {
                        vec![format!("{case_id}::{}", stages[stage_idx - 1].id)]
                    };
                    dag_nodes.push(SweepDagStageNode {
                        node_id: node_id.clone(),
                        case_index,
                        case_id: case_id.clone(),
                        stage_id: stage.id.clone(),
                        stage_kind: stage.stage_kind,
                        predecessors,
                        route_target: resolve_route_target(active_routing, stage.stage_kind),
                        frequency_band: None,
                    });
                    if stage_idx + 1 == stages.len() {
                        case_terminals.push(node_id);
                    }
                }
            }
            SweepStatePolicy::Continuation { carry_ports, .. } => {
                let last_stage_id = stages
                    .last()
                    .expect("non-empty executable stages validated")
                    .id
                    .as_str();
                for (stage_idx, stage) in stages.iter().enumerate() {
                    let node_id = format!("{case_id}::{}", stage.id);
                    let mut predecessors = Vec::new();
                    if stage_idx == 0 {
                        if local_i == 0 {
                            predecessors.extend(entry_predecessors.iter().cloned());
                        } else if let Some(prev_cid) = &prev_case_id {
                            push_unique(
                                &mut predecessors,
                                format!("{prev_cid}::{last_stage_id}"),
                            );
                        }
                    } else {
                        push_unique(
                            &mut predecessors,
                            format!("{case_id}::{}", stages[stage_idx - 1].id),
                        );
                    }
                    if local_i > 0 {
                        if let Some(prev_cid) = &prev_case_id {
                            for rule in carry_ports {
                                if rule.to_stage_id == stage.id {
                                    push_unique(
                                        &mut predecessors,
                                        format!("{prev_cid}::{}", rule.from_stage_id),
                                    );
                                }
                            }
                        }
                    }
                    dag_nodes.push(SweepDagStageNode {
                        node_id: node_id.clone(),
                        case_index,
                        case_id: case_id.clone(),
                        stage_id: stage.id.clone(),
                        stage_kind: stage.stage_kind,
                        predecessors,
                        route_target: resolve_route_target(active_routing, stage.stage_kind),
                        frequency_band: None,
                    });
                    if stage_idx + 1 == stages.len() {
                        case_terminals.push(node_id);
                    }
                }
            }
            SweepStatePolicy::PipelinedContinuation {
                carry_ports,
                sequential_prefix_until_stage_id,
                ..
            } => {
                let prefix_idx = stages
                    .iter()
                    .position(|s| s.id == *sequential_prefix_until_stage_id)
                    .expect("prefix stage validated");
                let prefix_stage_id = stages[prefix_idx].id.as_str();

                // Prefix stages (0..=prefix_idx): chained sequentially across cases
                for (stage_idx, stage) in stages[..=prefix_idx].iter().enumerate() {
                    let node_id = format!("{case_id}::{}", stage.id);
                    let mut predecessors = Vec::new();
                    if stage_idx == 0 {
                        if local_i == 0 {
                            predecessors.extend(entry_predecessors.iter().cloned());
                        } else if let Some(prev_cid) = &prev_case_id {
                            push_unique(
                                &mut predecessors,
                                format!("{prev_cid}::{prefix_stage_id}"),
                            );
                        }
                    } else {
                        push_unique(
                            &mut predecessors,
                            format!("{case_id}::{}", stages[stage_idx - 1].id),
                        );
                    }
                    if local_i > 0 {
                        if let Some(prev_cid) = &prev_case_id {
                            for rule in carry_ports {
                                if rule.to_stage_id == stage.id {
                                    push_unique(
                                        &mut predecessors,
                                        format!("{prev_cid}::{}", rule.from_stage_id),
                                    );
                                }
                            }
                        }
                    }
                    dag_nodes.push(SweepDagStageNode {
                        node_id,
                        case_index,
                        case_id: case_id.clone(),
                        stage_id: stage.id.clone(),
                        stage_kind: stage.stage_kind,
                        predecessors,
                        route_target: resolve_route_target(active_routing, stage.stage_kind),
                        frequency_band: None,
                    });
                }

                // Downstream stateless spectral consumers: depend ONLY on this case's prefix stage
                let prefix_node_id = format!("{case_id}::{prefix_stage_id}");
                for consumer in &stages[prefix_idx + 1..] {
                    let bands = stage_bands.get(&consumer.id);
                    let band_count = bands.map_or(1, Vec::len);
                    for band_index in 0..band_count {
                        let band = bands.map(|bands| bands[band_index]);
                        let node_id = match band {
                            Some(band) => frequency_band_node_id(&case_id, &consumer.id, &band),
                            _ => format!("{case_id}::{}", consumer.id),
                        };
                        dag_nodes.push(SweepDagStageNode {
                            node_id: node_id.clone(),
                            case_index,
                            case_id: case_id.clone(),
                            stage_id: consumer.id.clone(),
                            stage_kind: consumer.stage_kind,
                            predecessors: vec![prefix_node_id.clone()],
                            route_target: resolve_route_target(active_routing, consumer.stage_kind),
                            frequency_band: band,
                        });
                        case_terminals.push(node_id);
                    }
                }
            }
        }

        all_terminals.extend(case_terminals.iter().cloned());
        last_case_terminals = case_terminals;
        prev_case_id = Some(case_id);
    }

    let (natural_parallelism, is_pure_serial, terminal_node_ids) = match &loop_node.state_policy {
        SweepStatePolicy::Independent { .. } => (local_tuples.len(), false, all_terminals),
        SweepStatePolicy::Continuation { .. } => (1, true, last_case_terminals),
        SweepStatePolicy::PipelinedContinuation { .. } => {
            let bands_per_case = stage_bands.values().map(Vec::len).max().unwrap_or(1);
            (
                local_tuples.len().saturating_mul(bands_per_case),
                false,
                all_terminals,
            )
        }
    };

    Ok(LevelExpansionResult {
        terminal_node_ids,
        natural_parallelism,
        is_pure_serial,
    })
}
