//! Inert in-memory `fm_get_model` projection and opaque grant/scope/revision-bound
//! pagination cursor store for `observer.v1` (P05).
//!
//! Reads ONLY borrowed in-memory `SceneDocument` state under a single brief read
//! lock. Never clones `SessionStateResponse` or `SceneDocument`, never runs
//! Python or touches disk, never infers physics from object name or role, and
//! never exposes free-form user names, notes, tags, visualization hints, file
//! paths, or raw geometry/STL payloads.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use fullmag_application::agent_control::{
    validate_cursor_handle, validate_domain_id, AllowedSiParameter, Availability, DecimalU64,
    FiniteF64, GrantId, ModelMaterialSummary, ModelObjectSummary, ModelQuery, ModelSummary,
    Observation, ObservationData, ObservationSource, ReadContext, ReadError, ReadQuery,
    SiParameterValue, WarningCode, DEFAULT_PAGE_LIMIT,
};
use fullmag_authoring::{
    KnownSceneSpinTorque, SceneCouplingEndpoint, SceneCouplingKind, SceneDocument,
    SceneMaterialAsset, SceneObject, SceneSpinTorque, SceneStructuredCurrentClosure,
    SceneTunnelBarrier, ScriptBuilderMagneticInteractionKind,
};
use fullmag_ir::{
    AbsorbingBoundaryIR, MagnetizationConstraintIR, SelectionDefinitionIR, SelectionExprIR,
    SelectionLimits,
};
use ring::rand::{SecureRandom, SystemRandom};

use crate::agent_control::auth::GrantStore;
use crate::agent_control::context::{resolve_bound_and_project, BoundRead};
use crate::types::{AppState, SessionStateResponse};

/// Default TTL for opaque `fm_get_model` pagination cursors (spec §6.3).
pub(crate) const MODEL_CURSOR_TTL: Duration = Duration::from_secs(60);

/// Maximum retained opaque `fm_get_model` cursors per grant (spec §6.3).
pub(crate) const MAX_MODEL_CURSORS_PER_GRANT: usize = 32;

const MODEL_TOOL_NAME: &str = "fm_get_model";
const MODEL_CURSOR_PREFIX: &str = "mcur-";

/// Pure pagination selector for [`summarize_model`].
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct ModelPage {
    pub object_id: Option<String>,
    pub offset: usize,
    pub limit: usize,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct ModelCursorBinding {
    grant_id: GrantId,
    tool_name: &'static str,
    api_instance_id: String,
    canonical_session_scope: String,
    filter_object_id: Option<String>,
}

struct ModelCursorEntry {
    binding: ModelCursorBinding,
    scene_revision: u64,
    offset: usize,
    expires_at: Instant,
}

#[derive(Default)]
struct ModelCursorState {
    entries: HashMap<String, ModelCursorEntry>,
    per_grant_order: HashMap<GrantId, VecDeque<String>>,
}

/// Process-local opaque cursor store bound to `(grant_id, tool_name,
/// api_instance_id, canonical_session_scope, filter, scene_revision)`.
pub(crate) struct ModelCursorStore {
    ttl: Duration,
    max_per_grant: usize,
    rng: SystemRandom,
    state: Mutex<ModelCursorState>,
}

impl std::fmt::Debug for ModelCursorStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let count = self.state.lock().map(|g| g.entries.len()).unwrap_or(0);
        f.debug_struct("ModelCursorStore")
            .field("ttl", &self.ttl)
            .field("max_per_grant", &self.max_per_grant)
            .field("cursor_count", &count)
            .finish()
    }
}

impl Default for ModelCursorStore {
    fn default() -> Self {
        Self::new()
    }
}

impl ModelCursorStore {
    pub(crate) fn new() -> Self {
        Self::new_with_limits(MODEL_CURSOR_TTL, MAX_MODEL_CURSORS_PER_GRANT)
    }

    pub(crate) fn new_with_limits(ttl: Duration, max_per_grant: usize) -> Self {
        Self {
            ttl,
            max_per_grant: max_per_grant.max(1),
            rng: SystemRandom::new(),
            state: Mutex::new(ModelCursorState::default()),
        }
    }

    /// Hook into `GrantStore` so grant revocation immediately purges all model
    /// pagination cursors owned by the revoked grant.
    pub(crate) fn attach_to_grant_store(self: &Arc<Self>, grants: &GrantStore) {
        let weak = Arc::downgrade(self);
        grants.register_revocation_callback(Arc::new(move |grant_id| {
            if let Some(store) = weak.upgrade() {
                store.purge_grant(grant_id);
            }
        }));
    }

    /// Immediately purge every cached cursor owned by `grant_id`.
    pub(crate) fn purge_grant(&self, grant_id: &GrantId) {
        let mut guard = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(queue) = guard.per_grant_order.remove(grant_id) {
            for handle in queue {
                guard.entries.remove(&handle);
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn len_for_grant(&self, grant_id: &GrantId) -> usize {
        let guard = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard
            .per_grant_order
            .get(grant_id)
            .map(VecDeque::len)
            .unwrap_or(0)
    }

    fn resolve(
        &self,
        handle: &str,
        ctx: &ReadContext,
        bound: &BoundRead,
        current_scene_revision: Option<u64>,
        now: Instant,
    ) -> Result<usize, ReadError> {
        validate_cursor_handle(handle).map_err(|_| ReadError::InvalidCursor)?;
        let expected_binding = ModelCursorBinding {
            grant_id: ctx.grant_id.clone(),
            tool_name: MODEL_TOOL_NAME,
            api_instance_id: bound.live_ref.api_instance_id.clone(),
            canonical_session_scope: bound.canonical_session_scope.clone(),
            filter_object_id: None,
        };

        let mut guard = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        prune_expired(&mut guard, now);

        let Some(entry) = guard.entries.get(handle) else {
            return Err(ReadError::InvalidCursor);
        };
        // Unified S02 expiry rule: `now >= expires_at` is expired, matching GrantStore.
        if now >= entry.expires_at || entry.binding != expected_binding {
            return Err(ReadError::InvalidCursor);
        }
        if current_scene_revision != Some(entry.scene_revision) {
            return Err(ReadError::RevisionConflict);
        }
        Ok(entry.offset)
    }

    fn issue(
        &self,
        ctx: &ReadContext,
        bound: &BoundRead,
        scene_revision: u64,
        next_offset: usize,
        now: Instant,
    ) -> Result<String, ReadError> {
        let mut entropy = [0u8; 24];
        self.rng
            .fill(&mut entropy)
            .map_err(|_| ReadError::IntegrityMismatch {
                diagnostic_id: "model_cursor_rng_unavailable".to_string(),
            })?;
        let mut handle = String::with_capacity(MODEL_CURSOR_PREFIX.len() + 32);
        handle.push_str(MODEL_CURSOR_PREFIX);
        URL_SAFE_NO_PAD.encode_string(entropy, &mut handle);

        let binding = ModelCursorBinding {
            grant_id: ctx.grant_id.clone(),
            tool_name: MODEL_TOOL_NAME,
            api_instance_id: bound.live_ref.api_instance_id.clone(),
            canonical_session_scope: bound.canonical_session_scope.clone(),
            filter_object_id: None,
        };

        let mut guard = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let state = &mut *guard;
        prune_expired(state, now);

        let queue = state
            .per_grant_order
            .entry(ctx.grant_id.clone())
            .or_default();
        while queue.len() >= self.max_per_grant {
            if let Some(oldest) = queue.pop_front() {
                state.entries.remove(&oldest);
            }
        }
        queue.push_back(handle.clone());
        state.entries.insert(
            handle.clone(),
            ModelCursorEntry {
                binding,
                scene_revision,
                offset: next_offset,
                expires_at: now + self.ttl,
            },
        );
        Ok(handle)
    }
}

fn prune_expired(state: &mut ModelCursorState, now: Instant) {
    state.entries.retain(|_, entry| now < entry.expires_at);
    for queue in state.per_grant_order.values_mut() {
        queue.retain(|handle| state.entries.contains_key(handle));
    }
    state.per_grant_order.retain(|_, queue| !queue.is_empty());
}

fn non_empty_code(raw: &str, fallback: &'static str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        fallback.to_string()
    } else {
        trimmed.to_string()
    }
}

fn insert_finite_si(
    map: &mut BTreeMap<AllowedSiParameter, SiParameterValue>,
    param: AllowedSiParameter,
    raw: Option<f64>,
) {
    if let Some(val) = raw {
        if let Ok(finite) = FiniteF64::new(val) {
            map.insert(
                param,
                SiParameterValue {
                    value: finite,
                    unit: param.unit().to_string(),
                },
            );
        }
    }
}

fn project_material(mat: &SceneMaterialAsset) -> ModelMaterialSummary {
    let props = &mat.properties;
    let mut si_parameters = BTreeMap::new();
    insert_finite_si(&mut si_parameters, AllowedSiParameter::Ms, props.ms);
    insert_finite_si(&mut si_parameters, AllowedSiParameter::Aex, props.aex);
    insert_finite_si(&mut si_parameters, AllowedSiParameter::APerp, props.a_perp);
    insert_finite_si(&mut si_parameters, AllowedSiParameter::Alpha, props.alpha);
    insert_finite_si(&mut si_parameters, AllowedSiParameter::Ku1, props.ku1);
    insert_finite_si(&mut si_parameters, AllowedSiParameter::Ku2, props.ku2);
    insert_finite_si(&mut si_parameters, AllowedSiParameter::Kc1, props.kc1);
    insert_finite_si(&mut si_parameters, AllowedSiParameter::Kc2, props.kc2);
    insert_finite_si(&mut si_parameters, AllowedSiParameter::Kc3, props.kc3);
    insert_finite_si(&mut si_parameters, AllowedSiParameter::Dind, props.dind);
    insert_finite_si(&mut si_parameters, AllowedSiParameter::Dbulk, props.dbulk);
    insert_finite_si(&mut si_parameters, AllowedSiParameter::Tc, props.tc);
    insert_finite_si(
        &mut si_parameters,
        AllowedSiParameter::DensityKgM3,
        props.density_kg_m3,
    );
    insert_finite_si(
        &mut si_parameters,
        AllowedSiParameter::YoungsModulusPa,
        props.youngs_modulus_pa,
    );
    insert_finite_si(
        &mut si_parameters,
        AllowedSiParameter::PoissonsRatio,
        props.poissons_ratio,
    );

    ModelMaterialSummary {
        material_id: mat.id.clone(),
        material_class: mat.material_class.as_str().to_string(),
        si_parameters,
    }
}

fn interaction_kind_code(kind: ScriptBuilderMagneticInteractionKind) -> &'static str {
    match kind {
        ScriptBuilderMagneticInteractionKind::Exchange => "exchange",
        ScriptBuilderMagneticInteractionKind::Demag => "demag",
        ScriptBuilderMagneticInteractionKind::InterfacialDmi => "interfacial_dmi",
        ScriptBuilderMagneticInteractionKind::RotatedInterfacialDmi => "rotated_interfacial_dmi",
        ScriptBuilderMagneticInteractionKind::BulkDmi => "bulk_dmi",
        ScriptBuilderMagneticInteractionKind::UniaxialAnisotropy => "uniaxial_anisotropy",
        ScriptBuilderMagneticInteractionKind::CubicAnisotropy => "cubic_anisotropy",
        ScriptBuilderMagneticInteractionKind::Elasticity => "elasticity",
        ScriptBuilderMagneticInteractionKind::Magnetoelastic => "magnetoelastic",
    }
}

fn has_enabled_absorbing_boundary(boundary: &AbsorbingBoundaryIR) -> bool {
    match boundary {
        AbsorbingBoundaryIR::Legacy(_) => true,
        AbsorbingBoundaryIR::Layers(layers) => layers.layers.iter().any(|layer| layer.enabled),
    }
}

fn coupling_endpoint_object(endpoint: &SceneCouplingEndpoint) -> &str {
    match endpoint {
        SceneCouplingEndpoint::Object { object }
        | SceneCouplingEndpoint::Region { object, .. }
        | SceneCouplingEndpoint::Surface { object, .. } => object.as_str(),
    }
}

/// Sound conservative tri-state abstraction of `SelectionExprIR` membership for
/// a specific `target_object_id` without compiling meshes, geometry occupancy,
/// or `domain.active_mask` (`crates/fullmag-plan/src/selection/certificate.rs:686-845`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum TriStateMembership {
    /// The selection expression provably evaluates to `true` on every DOF
    /// belonging to `target_object_id`.
    ConfirmedMember,
    /// The selection expression provably evaluates to `false` on every DOF
    /// belonging to `target_object_id`.
    ConfirmedExcluded,
    /// Membership depends on runtime geometry, subregions, scalar predicates,
    /// shared-interface overlap with another object, `domain.active_mask`, or
    /// an unresolved/cyclic/over-budget selection reference.
    Unknown,
}

/// Evaluate `expr` for `target_object_id` using sound conservative tri-state
/// semantics aligned with `crates/fullmag-plan/src/selection/certificate.rs`
/// and FEM shared-interface object membership (`crates/fullmag-plan/src/selection/fem.rs`).
pub(crate) fn evaluate_selector_membership(
    expr: &SelectionExprIR,
    definitions: &[SelectionDefinitionIR],
    target_object_id: &str,
) -> TriStateMembership {
    let limits = SelectionLimits::default();
    let mut visiting = BTreeSet::new();
    let mut remaining_nodes = limits.max_nodes;
    evaluate_selector_membership_inner(
        expr,
        definitions,
        target_object_id,
        &mut visiting,
        0,
        limits.max_depth,
        &mut remaining_nodes,
    )
}

fn evaluate_selector_membership_inner<'a>(
    expr: &'a SelectionExprIR,
    definitions: &'a [SelectionDefinitionIR],
    target_object_id: &str,
    visiting: &mut BTreeSet<&'a str>,
    depth: usize,
    max_depth: usize,
    remaining_nodes: &mut usize,
) -> TriStateMembership {
    if depth > max_depth || *remaining_nodes == 0 {
        return TriStateMembership::Unknown;
    }
    *remaining_nodes -= 1;

    match expr {
        // In `certificate.rs:696-700`, `InObject { object_id }` checks
        // `membership.object_ids.contains(object_id)`. On every DOF belonging
        // to `target_object_id`, `object_id == target_object_id` is always true.
        // Because FEM shared interface DOFs can belong to multiple objects
        // (`fem.rs:99`), a different `object_id` cannot be assumed false on all
        // DOFs of `target_object_id` without topology compilation.
        SelectionExprIR::InObject { object_id } => {
            if object_id == target_object_id {
                TriStateMembership::ConfirmedMember
            } else {
                TriStateMembership::Unknown
            }
        }
        SelectionExprIR::And { expressions } => {
            if expressions.is_empty() {
                return TriStateMembership::Unknown;
            }
            let mut all_confirmed = true;
            for child in expressions {
                match evaluate_selector_membership_inner(
                    child,
                    definitions,
                    target_object_id,
                    visiting,
                    depth + 1,
                    max_depth,
                    remaining_nodes,
                ) {
                    TriStateMembership::ConfirmedExcluded => {
                        return TriStateMembership::ConfirmedExcluded;
                    }
                    TriStateMembership::ConfirmedMember => {}
                    TriStateMembership::Unknown => {
                        all_confirmed = false;
                    }
                }
            }
            if all_confirmed {
                TriStateMembership::ConfirmedMember
            } else {
                TriStateMembership::Unknown
            }
        }
        SelectionExprIR::Or { expressions } => {
            if expressions.is_empty() {
                return TriStateMembership::ConfirmedExcluded;
            }
            let mut all_excluded = true;
            for child in expressions {
                match evaluate_selector_membership_inner(
                    child,
                    definitions,
                    target_object_id,
                    visiting,
                    depth + 1,
                    max_depth,
                    remaining_nodes,
                ) {
                    TriStateMembership::ConfirmedMember => {
                        return TriStateMembership::ConfirmedMember;
                    }
                    TriStateMembership::ConfirmedExcluded => {}
                    TriStateMembership::Unknown => {
                        all_excluded = false;
                    }
                }
            }
            if all_excluded {
                TriStateMembership::ConfirmedExcluded
            } else {
                TriStateMembership::Unknown
            }
        }
        SelectionExprIR::Xor { expressions } => {
            if expressions.is_empty() {
                return TriStateMembership::ConfirmedExcluded;
            }
            let mut odd_members = false;
            for child in expressions {
                match evaluate_selector_membership_inner(
                    child,
                    definitions,
                    target_object_id,
                    visiting,
                    depth + 1,
                    max_depth,
                    remaining_nodes,
                ) {
                    TriStateMembership::ConfirmedMember => {
                        odd_members = !odd_members;
                    }
                    TriStateMembership::ConfirmedExcluded => {}
                    TriStateMembership::Unknown => {
                        return TriStateMembership::Unknown;
                    }
                }
            }
            if odd_members {
                TriStateMembership::ConfirmedMember
            } else {
                TriStateMembership::ConfirmedExcluded
            }
        }
        // In `certificate.rs:791-801`, `Not { expression }` evaluates
        // `domain.active_mask[index] && !eval(expression)`.
        // When `expression` is provably true (`ConfirmedMember`), `Not` is
        // provably false (`ConfirmedExcluded`). When `expression` is false or
        // unknown, `Not` depends on `domain.active_mask` (`Unknown`), so
        // inert summary reads never attach `frozen_spins` to unverified or
        // non-magnetic objects.
        SelectionExprIR::Not { expression } => match evaluate_selector_membership_inner(
            expression,
            definitions,
            target_object_id,
            visiting,
            depth + 1,
            max_depth,
            remaining_nodes,
        ) {
            TriStateMembership::ConfirmedMember => TriStateMembership::ConfirmedExcluded,
            TriStateMembership::ConfirmedExcluded | TriStateMembership::Unknown => {
                TriStateMembership::Unknown
            }
        },
        SelectionExprIR::Ref { selection_id } => {
            if !visiting.insert(selection_id.as_str()) {
                return TriStateMembership::Unknown;
            }
            let resolved = definitions
                .iter()
                .find(|def| def.id == *selection_id)
                .map_or(TriStateMembership::Unknown, |def| {
                    evaluate_selector_membership_inner(
                        &def.expression,
                        definitions,
                        target_object_id,
                        visiting,
                        depth + 1,
                        max_depth,
                        remaining_nodes,
                    )
                });
            visiting.remove(selection_id.as_str());
            resolved
        }
        SelectionExprIR::InRegion { .. }
        | SelectionExprIR::AllMagnetic {}
        | SelectionExprIR::InsideGeometry { .. }
        | SelectionExprIR::Compare { .. }
        | SelectionExprIR::Approx { .. }
        | SelectionExprIR::Between { .. } => TriStateMembership::Unknown,
    }
}

/// Collect ONLY explicitly enabled physics modules attached to `obj.id`.
/// Never infers physics from `obj.name`, `obj.role`, `obj.tags`, `obj.notes`,
/// `obj.visualization_hint`, or disabled entries.
fn explicit_physics_modules(scene: &SceneDocument, obj: &SceneObject) -> Vec<String> {
    let mut modules: BTreeSet<&'static str> = BTreeSet::new();

    for entry in &obj.physics_stack {
        if entry.enabled {
            modules.insert(interaction_kind_code(entry.kind));
        }
    }

    if obj
        .absorbing_boundary
        .as_ref()
        .is_some_and(has_enabled_absorbing_boundary)
    {
        modules.insert("absorbing_boundary");
    }

    if scene
        .elasticity_modules
        .iter()
        .any(|m| m.object_id == obj.id)
    {
        modules.insert("elasticity");
    }
    if scene
        .magnetoelastic_modules
        .iter()
        .any(|m| m.object_id == obj.id)
    {
        modules.insert("magnetoelastic");
    }
    if scene
        .piezoelectric_modules
        .iter()
        .any(|m| m.object_id == obj.id)
    {
        modules.insert("piezoelectric");
    }

    if scene.current_transports.iter().any(|ct| {
        ct.known().is_some_and(|known| {
            known.domain.iter().any(|r| r.object_id == obj.id)
                || known.materials.iter().any(|m| m.region.object_id == obj.id)
                || matches!(
                    &known.structured_current_closure,
                    Some(SceneStructuredCurrentClosure::ClosedGeometry { source_cuts, .. })
                        if source_cuts.iter().any(|cut| cut.region.object_id == obj.id)
                )
        })
    }) {
        modules.insert("current_transport");
    }

    if scene.spin_transports.iter().any(|st| {
        st.known().is_some_and(|known| {
            known.domain.iter().any(|r| r.object_id == obj.id)
                || known.materials.iter().any(|m| m.region.object_id == obj.id)
        })
    }) {
        modules.insert("spin_transport");
    }

    for torque in &scene.spin_torques {
        if let SceneSpinTorque::Known(known) = torque {
            match known {
                KnownSceneSpinTorque::Slonczewski {
                    target: Some(t), ..
                } if t.object_id == obj.id => {
                    modules.insert("slonczewski_spin_torque");
                }
                KnownSceneSpinTorque::ZhangLi {
                    target: Some(t), ..
                } if t.object_id == obj.id => {
                    modules.insert("zhang_li_spin_torque");
                }
                KnownSceneSpinTorque::PrescribedSot {
                    target: Some(t), ..
                } if t.object_id == obj.id => {
                    modules.insert("prescribed_sot");
                }
                KnownSceneSpinTorque::DriftDiffusionSpinTorque { target, .. }
                    if target.object_id == obj.id =>
                {
                    modules.insert("drift_diffusion_spin_torque");
                }
                _ => {}
            }
        }
    }

    for constraint in &scene.magnetization_constraints {
        let MagnetizationConstraintIR::FrozenSpins(fs) = constraint;
        if fs.enabled
            && evaluate_selector_membership(&fs.selector, &scene.selections, &obj.id)
                == TriStateMembership::ConfirmedMember
        {
            modules.insert("frozen_spins");
        }
    }

    for coupling in &scene.couplings {
        if coupling.enabled
            && (coupling_endpoint_object(&coupling.source) == obj.id
                || coupling_endpoint_object(&coupling.target) == obj.id)
        {
            let code = match coupling.kind {
                SceneCouplingKind::Exchange => "exchange_coupling",
                SceneCouplingKind::Rkky => "rkky_coupling",
                SceneCouplingKind::InterlayerExchange => "interlayer_exchange",
            };
            modules.insert(code);
        }
    }

    for barrier in &scene.tunnel_barriers {
        if let SceneTunnelBarrier::Known(known) = barrier {
            if known.enabled
                && known
                    .surface_selector
                    .referenced_object_ids()
                    .contains(&obj.id.as_str())
            {
                modules.insert("tunnel_barrier");
            }
        }
    }

    for bias in &scene.exchange_bias_interfaces {
        if bias.known().is_some_and(|known| {
            known.enabled
                && known
                    .surface_selector
                    .referenced_object_ids()
                    .contains(&obj.id.as_str())
        }) {
            modules.insert("exchange_bias");
        }
    }

    for ia in &scene.interfacial_anisotropies {
        if ia.known().is_some_and(|known| {
            known.enabled
                && known
                    .surface_selector
                    .referenced_object_ids()
                    .contains(&obj.id.as_str())
        }) {
            modules.insert("interfacial_anisotropy");
        }
    }

    modules.into_iter().map(str::to_owned).collect()
}

fn project_object(scene: &SceneDocument, obj: &SceneObject) -> ModelObjectSummary {
    let material_ref = if obj.material_ref.is_empty() {
        None
    } else {
        scene
            .materials
            .iter()
            .find(|mat| mat.id == obj.material_ref)
            .map(project_material)
    };

    ModelObjectSummary {
        object_id: obj.id.clone(),
        role: non_empty_code(&obj.role, "unknown"),
        geometry_kind: non_empty_code(&obj.geometry.geometry_kind, "unknown"),
        material_ref,
        physics_modules: explicit_physics_modules(scene, obj),
    }
}

fn validate_projected_object(obj: &ModelObjectSummary) -> Result<(), ReadError> {
    validate_domain_id(&obj.object_id, "object_id").map_err(|_| ReadError::IntegrityMismatch {
        diagnostic_id: "scene_object_id_invalid".to_string(),
    })?;
    validate_domain_id(&obj.role, "role").map_err(|_| ReadError::IntegrityMismatch {
        diagnostic_id: "scene_object_role_invalid".to_string(),
    })?;
    validate_domain_id(&obj.geometry_kind, "geometry_kind").map_err(|_| {
        ReadError::IntegrityMismatch {
            diagnostic_id: "scene_geometry_kind_invalid".to_string(),
        }
    })?;
    if let Some(ref mat) = obj.material_ref {
        validate_domain_id(&mat.material_id, "material_id").map_err(|_| {
            ReadError::IntegrityMismatch {
                diagnostic_id: "scene_material_id_invalid".to_string(),
            }
        })?;
    }
    Ok(())
}

/// Pure borrowed projection of `SceneDocument` into a bounded [`ModelSummary`].
/// Zero clones of `SessionStateResponse` or `SceneDocument`; strictly sorted by
/// stable `object_id`.
pub(crate) fn summarize_model(snapshot: &SessionStateResponse, page: ModelPage) -> ModelSummary {
    let Some(scene) = snapshot.scene_document.as_ref() else {
        return ModelSummary {
            total_objects: DecimalU64::ZERO,
            objects: Vec::new(),
        };
    };

    let total_objects = DecimalU64::new(scene.objects.len() as u64);

    if let Some(ref target_id) = page.object_id {
        let objects = scene
            .objects
            .iter()
            .find(|obj| obj.id == *target_id)
            .map(|obj| vec![project_object(scene, obj)])
            .unwrap_or_default();
        return ModelSummary {
            total_objects,
            objects,
        };
    }

    let mut sorted_refs: Vec<&SceneObject> = scene.objects.iter().collect();
    sorted_refs.sort_by(|a, b| a.id.cmp(&b.id));

    let objects = sorted_refs
        .into_iter()
        .skip(page.offset)
        .take(page.limit)
        .map(|obj| project_object(scene, obj))
        .collect();

    ModelSummary {
        total_objects,
        objects,
    }
}

/// Resolve the pinned session and return a bounded `fm_get_model` [`Observation`]
/// under a single brief read lock without cloning `SessionStateResponse`.
pub(crate) async fn get_model(
    state: &Arc<AppState>,
    grants: &Arc<GrantStore>,
    cursors: &Arc<ModelCursorStore>,
    ctx: &ReadContext,
    query: &ModelQuery,
) -> Result<Observation, ReadError> {
    get_model_at(state, grants, cursors, ctx, query, Instant::now()).await
}

/// Deterministic-clock entrypoint for `fm_get_model` cursor TTL verification.
pub(crate) async fn get_model_at(
    state: &Arc<AppState>,
    grants: &Arc<GrantStore>,
    cursors: &Arc<ModelCursorStore>,
    ctx: &ReadContext,
    query: &ModelQuery,
    now: Instant,
) -> Result<Observation, ReadError> {
    ReadQuery::GetModel(query.clone()).validate()?;

    resolve_bound_and_project(state, grants, ctx, Some(&query.expected), |bound, snapshot| {
        let Some(scene) = snapshot.scene_document.as_ref() else {
            if let Some(ref handle) = query.cursor {
                cursors.resolve(handle, ctx, bound, None, now)?;
            }
            return Ok(Observation::unavailable(
                bound.live_ref.clone(),
                ObservationSource::SceneDocument,
                DecimalU64::ZERO,
                vec![WarningCode::SceneNotLoaded],
            ));
        };

        let scene_rev = DecimalU64::new(scene.revision);

        if let Some(ref target_id) = query.object_id {
            let summary = summarize_model(
                snapshot,
                ModelPage {
                    object_id: Some(target_id.clone()),
                    offset: 0,
                    limit: 1,
                },
            );
            if summary.objects.is_empty() {
                return Ok(Observation::unavailable(
                    bound.live_ref.clone(),
                    ObservationSource::SceneDocument,
                    scene_rev,
                    vec![WarningCode::ObjectNotFound],
                ));
            }
            for obj in &summary.objects {
                validate_projected_object(obj)?;
            }
            return Ok(Observation {
                ref_pin: bound.live_ref.clone(),
                source: ObservationSource::SceneDocument,
                revision: scene_rev,
                availability: Availability::Available,
                data: Some(ObservationData::Model(summary)),
                warnings: Vec::new(),
                truncated: false,
                next_cursor: None,
            });
        }

        let offset = if let Some(ref handle) = query.cursor {
            let resolved = cursors.resolve(handle, ctx, bound, Some(scene.revision), now)?;
            if resolved > scene.objects.len() {
                return Err(ReadError::InvalidCursor);
            }
            resolved
        } else {
            0
        };

        let limit = usize::from(query.limit.unwrap_or(DEFAULT_PAGE_LIMIT));
        let summary = summarize_model(
            snapshot,
            ModelPage {
                object_id: None,
                offset,
                limit,
            },
        );
        for obj in &summary.objects {
            validate_projected_object(obj)?;
        }

        let next_offset = offset.saturating_add(summary.objects.len());
        let has_more = next_offset < scene.objects.len();
        let (truncated, next_cursor) = if has_more {
            let handle = cursors.issue(ctx, bound, scene.revision, next_offset, now)?;
            (true, Some(handle))
        } else {
            (false, None)
        };

        Ok(Observation {
            ref_pin: bound.live_ref.clone(),
            source: ObservationSource::SceneDocument,
            revision: scene_rev,
            availability: Availability::Available,
            data: Some(ObservationData::Model(summary)),
            warnings: Vec::new(),
            truncated,
            next_cursor,
        })
    })
    .await
}
