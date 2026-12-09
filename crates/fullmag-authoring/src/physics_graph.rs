//! Backend-neutral normalization of authored physics modules.
//!
//! The graph records presence and scope.  It deliberately does not contain
//! constitutive equations or mesh storage details; those remain in the family
//! payload and in the planner/backend lane.

use crate::{
    KnownSceneOerstedField, KnownSceneSpinTorque, SceneCurrentTransport, SceneDocument,
    SceneExchangeBiasInterface, SceneExternalCircuit, SceneInterfacialAnisotropy, SceneRegionRef,
    SceneSpinInterface, SceneSpinTransport, SceneSurfaceSelector, SceneTunnelBarrier,
};
use fullmag_ir::{DriveActivationIR, FieldTargetIR, PhysicsObjectIR, PhysicsObjectTypeIR};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PhysicsScopeRef {
    Global,
    Object {
        object_id: String,
    },
    Region {
        object_id: String,
        region_id: String,
    },
    Interface {
        side_a: SceneRegionRef,
        side_b: SceneRegionRef,
    },
    CrossObject {
        object_ids: Vec<String>,
    },
    Unresolved {
        reason: String,
        source_path: String,
    },
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum PhysicsActivation {
    Configured,
    Active,
    Inactive,
    Blocked,
    Unsupported,
    Unresolved,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PhysicsModulePresentation {
    pub family: String,
    pub label: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PhysicsModuleIR {
    pub id: String,
    pub kind: String,
    pub applies_to: Vec<PhysicsScopeRef>,
    pub solve_domain: Vec<SceneRegionRef>,
    pub depends_on: Vec<String>,
    pub activation: PhysicsActivation,
    pub authored_state: String,
    pub capability: String,
    pub source_path: String,
    pub presentation: PhysicsModulePresentation,
    pub family_payload: Value,
}

pub const MAGNETOELASTIC_REQUIRES_OBJECT_ELASTICITY: &str =
    "magnetoelastic_requires_object_elasticity";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PhysicsEdgeIR {
    pub kind: String,
    pub source_id: String,
    pub target_id: String,
    pub status: PhysicsActivation,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PhysicsGraphIR {
    pub schema_version: String,
    pub scene_revision: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub objects: Vec<PhysicsObjectIR>,
    pub modules: Vec<PhysicsModuleIR>,
    pub edges: Vec<PhysicsEdgeIR>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PhysicsGraphError {
    InvalidObjectBinding {
        object_id: String,
        reason: String,
    },
    DuplicateModuleId(String),
    MissingObject {
        object_id: String,
        source_path: String,
    },
    MissingRegion {
        object_id: String,
        region_id: String,
        source_path: String,
    },
}

impl fmt::Display for PhysicsGraphError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidObjectBinding { object_id, reason } => {
                write!(f, "object '{object_id}': {reason}")
            }
            Self::DuplicateModuleId(id) => write!(f, "duplicate physics module id '{id}'"),
            Self::MissingObject {
                object_id,
                source_path,
            } => write!(f, "{source_path} refers to missing object '{object_id}'"),
            Self::MissingRegion {
                object_id,
                region_id,
                source_path,
            } => write!(
                f,
                "{source_path} refers to missing region '{object_id}:{region_id}'"
            ),
        }
    }
}

impl std::error::Error for PhysicsGraphError {}

pub fn normalize_physics_graph(scene: &SceneDocument) -> Result<PhysicsGraphIR, PhysicsGraphError> {
    let objects = normalize_auxiliary_objects(scene)?;
    let object_ids: BTreeSet<&str> = scene
        .objects
        .iter()
        .map(|object| object.id.as_str())
        .collect();
    let mut modules = Vec::new();
    let mut edges = Vec::new();

    for (index, record) in scene.current_transports.iter().enumerate() {
        let source_path = format!("/current_transports/{index}");
        match record {
            SceneCurrentTransport::Known(current) => {
                let id = current.name.clone();
                let solve_domain = current_solve_domain(current);
                let solve_domain =
                    validate_domain(&solve_domain, &object_ids, scene, &source_path)?;
                let applies_to = scope_from_domain(&solve_domain);
                let activation = current_activation(current.current_density, current.model);
                push_module(
                    &mut modules,
                    PhysicsModuleIR {
                        id,
                        kind: "current_transport".to_string(),
                        applies_to,
                        solve_domain,
                        depends_on: Vec::new(),
                        activation,
                        authored_state: "authored".to_string(),
                        capability: "semantic_only".to_string(),
                        source_path,
                        presentation: current_presentation(current.model),
                        family_payload: serde_json::to_value(current).expect("current payload"),
                    },
                )?;
            }
            SceneCurrentTransport::Unsupported(record) => {
                let id = unsupported_id(&record.payload, "current", &source_path);
                push_module(
                    &mut modules,
                    unsupported_module(id, "current_transport", source_path, &record.payload),
                )?;
            }
        }
    }

    let statuses = module_statuses(&modules);
    for (index, record) in scene.spin_transports.iter().enumerate() {
        let source_path = format!("/spin_transports/{index}");
        match record {
            SceneSpinTransport::Known(spin) => {
                let solve_domain = validate_domain(&spin.domain, &object_ids, scene, &source_path)?;
                let own = if spin.mode == crate::SceneSpinTransportMode::Steady {
                    PhysicsActivation::Active
                } else {
                    PhysicsActivation::Configured
                };
                let activation = dependency_activation(own, &spin.current_source_id, &statuses);
                push_module(
                    &mut modules,
                    PhysicsModuleIR {
                        id: spin.id.clone(),
                        kind: "spin_transport".to_string(),
                        applies_to: scope_from_domain(&solve_domain),
                        solve_domain,
                        depends_on: vec![spin.current_source_id.clone()],
                        activation,
                        authored_state: "authored".to_string(),
                        capability: "semantic_only".to_string(),
                        source_path: source_path.clone(),
                        presentation: spin_transport_presentation(spin.mode),
                        family_payload: serde_json::to_value(spin).expect("spin payload"),
                    },
                )?;
                edges.push(PhysicsEdgeIR {
                    kind: "current_to_spin_transport".to_string(),
                    source_id: spin.current_source_id.clone(),
                    target_id: spin.id.clone(),
                    status: activation,
                    reason: None,
                });
                let statuses = module_statuses(&modules);
                for (interface_index, interface) in spin.interfaces.iter().enumerate() {
                    let interface_path = format!("{source_path}/interfaces/{interface_index}");
                    let (id, scope, sides) =
                        interface_module(interface, &object_ids, scene, &interface_path)?;
                    let interface_activation =
                        dependency_activation(PhysicsActivation::Active, &spin.id, &statuses);
                    push_module(
                        &mut modules,
                        PhysicsModuleIR {
                            id: id.clone(),
                            kind: "spin_interface".to_string(),
                            applies_to: vec![scope],
                            solve_domain: sides,
                            depends_on: vec![spin.id.clone()],
                            activation: interface_activation,
                            authored_state: "authored".to_string(),
                            capability: "semantic_only".to_string(),
                            source_path: interface_path,
                            presentation: interface_presentation(interface),
                            family_payload: serde_json::to_value(interface)
                                .expect("interface payload"),
                        },
                    )?;
                }
            }
            SceneSpinTransport::Unsupported(record) => {
                let id = unsupported_id(&record.payload, "spin", &source_path);
                push_module(
                    &mut modules,
                    unsupported_module(id, "spin_transport", source_path, &record.payload),
                )?;
            }
        }
    }

    let statuses = module_statuses(&modules);
    for (index, record) in scene.spin_torques.iter().enumerate() {
        let source_path = format!("/spin_torques/{index}");
        match record {
            crate::SceneSpinTorque::Known(torque) => {
                let id = torque.id().to_string();
                let dependency_edge_kind = if matches!(
                    torque,
                    KnownSceneSpinTorque::DriftDiffusionSpinTorque { .. }
                ) {
                    "spin_transport_to_torque"
                } else {
                    "current_to_torque"
                };
                let (scope, source_id) = torque_scope_and_source(torque);
                let solve_domain = scope_domain(&scope);
                validate_domain(&solve_domain, &object_ids, scene, &source_path)?;
                let own = PhysicsActivation::Active;
                let activation = source_id
                    .as_deref()
                    .map(|source| dependency_activation(own, source, &statuses))
                    .unwrap_or(own);
                push_module(
                    &mut modules,
                    PhysicsModuleIR {
                        id: id.clone(),
                        kind: "spin_torque".to_string(),
                        applies_to: vec![scope],
                        solve_domain,
                        depends_on: source_id.clone().into_iter().collect(),
                        activation,
                        authored_state: "authored".to_string(),
                        capability: "semantic_only".to_string(),
                        source_path,
                        presentation: torque_presentation(torque),
                        family_payload: serde_json::to_value(torque).expect("torque payload"),
                    },
                )?;
                if let Some(source_id) = source_id {
                    edges.push(PhysicsEdgeIR {
                        kind: dependency_edge_kind.to_string(),
                        source_id,
                        target_id: id,
                        status: activation,
                        reason: None,
                    });
                }
            }
            crate::SceneSpinTorque::Unsupported(record) => {
                let id = unsupported_id(&record.payload, "torque", &source_path);
                let activation = if record.payload.contains_key("current_source")
                    || record.payload.contains_key("target")
                {
                    PhysicsActivation::Unresolved
                } else {
                    PhysicsActivation::Unsupported
                };
                push_module(
                    &mut modules,
                    PhysicsModuleIR {
                        id,
                        kind: "unsupported".to_string(),
                        applies_to: vec![PhysicsScopeRef::Unresolved {
                            reason: "unknown spin torque record or target".to_string(),
                            source_path: source_path.clone(),
                        }],
                        solve_domain: Vec::new(),
                        depends_on: Vec::new(),
                        activation,
                        authored_state: "preserved".to_string(),
                        capability: "semantic_only".to_string(),
                        source_path,
                        presentation: unsupported_presentation(),
                        family_payload: Value::Object(record.payload.clone().into_iter().collect()),
                    },
                )?;
            }
        }
    }

    let statuses = module_statuses(&modules);
    for (index, record) in scene.oersted_fields.iter().enumerate() {
        let source_path = format!("/oersted_fields/{index}");
        match record {
            crate::SceneOerstedField::Known(field) => {
                let (id, source_id, scope, payload) = oersted_details(field);
                let activation = source_id
                    .as_deref()
                    .map(|source| {
                        dependency_activation(PhysicsActivation::Active, source, &statuses)
                    })
                    .unwrap_or(PhysicsActivation::Active);
                let solve_domain = scope_domain(&scope);
                push_module(
                    &mut modules,
                    PhysicsModuleIR {
                        id: id.clone(),
                        kind: "oersted_field".to_string(),
                        applies_to: vec![scope],
                        solve_domain,
                        depends_on: source_id.clone().into_iter().collect(),
                        activation,
                        authored_state: "authored".to_string(),
                        capability: "semantic_only".to_string(),
                        source_path,
                        presentation: oersted_presentation(field),
                        family_payload: payload,
                    },
                )?;
                if let Some(source_id) = source_id {
                    edges.push(PhysicsEdgeIR {
                        kind: "current_to_oersted".to_string(),
                        source_id,
                        target_id: id,
                        status: activation,
                        reason: None,
                    });
                }
            }
            crate::SceneOerstedField::Unsupported(record) => {
                let id = unsupported_id(&record.payload, "oersted", &source_path);
                push_module(
                    &mut modules,
                    unsupported_module(id, "oersted_field", source_path, &record.payload),
                )?;
            }
        }
    }

    for drive in &scene.field_drives.drives {
        let source_path = format!("/field_drives/drives[id={} ]", drive.id).replace(" ", "");
        let scope = field_scope(&drive.target, &object_ids, scene, &source_path)?;
        let activation = if !drive.enabled {
            PhysicsActivation::Inactive
        } else if matches!(drive.activation, DriveActivationIR::AllTimeEvolution {}) {
            PhysicsActivation::Active
        } else {
            PhysicsActivation::Configured
        };
        push_module(
            &mut modules,
            PhysicsModuleIR {
                id: drive.id.clone(),
                kind: "regional_field_drive".to_string(),
                applies_to: vec![scope],
                solve_domain: Vec::new(),
                depends_on: Vec::new(),
                activation,
                authored_state: "authored".to_string(),
                capability: "semantic_only".to_string(),
                source_path,
                presentation: presentation("regional_field_drive", "Regional field drive"),
                family_payload: serde_json::to_value(drive).expect("field drive payload"),
            },
        )?;
    }

    if let Some(field) = scene.study.external_field {
        let activation = if field.iter().all(|value| *value == 0.0) {
            PhysicsActivation::Inactive
        } else {
            PhysicsActivation::Active
        };
        push_module(
            &mut modules,
            PhysicsModuleIR {
                id: "field:external:global".to_string(),
                kind: "external_field".to_string(),
                applies_to: vec![PhysicsScopeRef::Global],
                solve_domain: Vec::new(),
                depends_on: Vec::new(),
                activation,
                authored_state: "authored".to_string(),
                capability: "semantic_only".to_string(),
                source_path: "/study/external_field".to_string(),
                presentation: presentation("external_field", "External magnetic field"),
                family_payload: serde_json::json!({"field_B_T": field}),
            },
        )?;
    }

    let mut elasticity_by_object: BTreeMap<String, String> = BTreeMap::new();
    for (index, module) in scene.elasticity_modules.iter().enumerate() {
        let source_path = format!("/elasticity_modules/{index}");
        let region = SceneRegionRef {
            object_id: module.object_id.clone(),
            region_id: None,
        };
        validate_region(&region, &object_ids, scene, &source_path)?;
        elasticity_by_object
            .entry(module.object_id.clone())
            .or_insert_with(|| module.id.clone());
        push_module(
            &mut modules,
            PhysicsModuleIR {
                id: module.id.clone(),
                kind: "elasticity".to_string(),
                applies_to: vec![PhysicsScopeRef::Object {
                    object_id: module.object_id.clone(),
                }],
                solve_domain: vec![region],
                depends_on: Vec::new(),
                activation: PhysicsActivation::Active,
                authored_state: "authored".to_string(),
                capability: "semantic_only".to_string(),
                source_path,
                presentation: presentation("elasticity", "Object elasticity"),
                family_payload: serde_json::to_value(module).expect("elasticity payload"),
            },
        )?;
    }

    let statuses = module_statuses(&modules);
    for (index, module) in scene.magnetoelastic_modules.iter().enumerate() {
        let source_path = format!("/magnetoelastic_modules/{index}");
        let region = SceneRegionRef {
            object_id: module.object_id.clone(),
            region_id: None,
        };
        validate_region(&region, &object_ids, scene, &source_path)?;
        let (depends_on, activation, capability, edge) =
            if let Some(elasticity_id) = elasticity_by_object.get(&module.object_id) {
                let activation =
                    dependency_activation(PhysicsActivation::Active, elasticity_id, &statuses);
                (
                    vec![elasticity_id.clone()],
                    activation,
                    "semantic_only".to_string(),
                    PhysicsEdgeIR {
                        kind: "elasticity_to_magnetoelastic".to_string(),
                        source_id: elasticity_id.clone(),
                        target_id: module.id.clone(),
                        status: activation,
                        reason: None,
                    },
                )
            } else {
                let missing_source = format!("missing:elasticity:{}", module.object_id);
                (
                    vec![missing_source.clone()],
                    PhysicsActivation::Blocked,
                    MAGNETOELASTIC_REQUIRES_OBJECT_ELASTICITY.to_string(),
                    PhysicsEdgeIR {
                        kind: "elasticity_to_magnetoelastic".to_string(),
                        source_id: missing_source,
                        target_id: module.id.clone(),
                        status: PhysicsActivation::Blocked,
                        reason: Some(MAGNETOELASTIC_REQUIRES_OBJECT_ELASTICITY.to_string()),
                    },
                )
            };
        push_module(
            &mut modules,
            PhysicsModuleIR {
                id: module.id.clone(),
                kind: "magnetoelastic".to_string(),
                applies_to: vec![PhysicsScopeRef::Object {
                    object_id: module.object_id.clone(),
                }],
                solve_domain: vec![region],
                depends_on,
                activation,
                authored_state: "authored".to_string(),
                capability,
                source_path,
                presentation: presentation("magnetoelastic", "Magnetoelastic coupling"),
                family_payload: serde_json::to_value(module).expect("magnetoelastic payload"),
            },
        )?;
        edges.push(edge);
    }

    let statuses = module_statuses(&modules);
    for (index, module) in scene.piezoelectric_modules.iter().enumerate() {
        let source_path = format!("/piezoelectric_modules/{index}");
        let region = SceneRegionRef {
            object_id: module.object_id.clone(),
            region_id: None,
        };
        validate_region(&region, &object_ids, scene, &source_path)?;
        let (depends_on, activation, capability, edge) =
            if let Some(elasticity_id) = elasticity_by_object.get(&module.object_id) {
                let activation =
                    dependency_activation(PhysicsActivation::Active, elasticity_id, &statuses);
                (
                    vec![elasticity_id.clone()],
                    activation,
                    "semantic_only".to_string(),
                    PhysicsEdgeIR {
                        kind: "elasticity_to_piezoelectric".to_string(),
                        source_id: elasticity_id.clone(),
                        target_id: module.id.clone(),
                        status: activation,
                        reason: None,
                    },
                )
            } else {
                let missing_source = format!("missing:elasticity:{}", module.object_id);
                (
                    vec![missing_source.clone()],
                    PhysicsActivation::Blocked,
                    "piezoelectric_requires_object_elasticity".to_string(),
                    PhysicsEdgeIR {
                        kind: "elasticity_to_piezoelectric".to_string(),
                        source_id: missing_source,
                        target_id: module.id.clone(),
                        status: PhysicsActivation::Blocked,
                        reason: Some("piezoelectric_requires_object_elasticity".to_string()),
                    },
                )
            };
        push_module(
            &mut modules,
            PhysicsModuleIR {
                id: module.id.clone(),
                kind: "piezoelectricity".to_string(),
                applies_to: vec![PhysicsScopeRef::Object {
                    object_id: module.object_id.clone(),
                }],
                solve_domain: vec![region],
                depends_on,
                activation,
                authored_state: "authored".to_string(),
                capability,
                source_path,
                presentation: presentation("piezoelectricity", "Piezoelectric coupling"),
                family_payload: serde_json::to_value(module).expect("piezoelectric payload"),
            },
        )?;
        edges.push(edge);
    }

    let statuses = module_statuses(&modules);
    for (index, drive) in scene.acoustic_drives.iter().enumerate() {
        let source_path = format!("/acoustic_drives/{index}");
        let drive_id = drive.drive_id().to_string();
        let object_id = drive.object_id().to_string();
        let region = SceneRegionRef {
            object_id: object_id.clone(),
            region_id: None,
        };
        validate_region(&region, &object_ids, scene, &source_path)?;
        let (depends_on, activation) =
            if let Some(elasticity_id) = elasticity_by_object.get(&object_id) {
                (
                    vec![elasticity_id.clone()],
                    dependency_activation(PhysicsActivation::Active, elasticity_id, &statuses),
                )
            } else {
                (Vec::new(), PhysicsActivation::Blocked)
            };
        let pres = match drive {
            fullmag_ir::AcousticDriveIR::IdtSurfaceTraction { .. } => {
                presentation("idt_surface_traction", "IDT surface acoustic drive")
            }
            fullmag_ir::AcousticDriveIR::PicosecondLaserStrain { .. } => {
                presentation("picosecond_laser_strain", "Picosecond laser strain pulse")
            }
            fullmag_ir::AcousticDriveIR::HarmonicSurfaceTraction { .. } => {
                presentation("harmonic_surface_traction", "Harmonic surface traction drive")
            }
        };
        push_module(
            &mut modules,
            PhysicsModuleIR {
                id: drive_id,
                kind: "acoustic_drive".to_string(),
                applies_to: vec![PhysicsScopeRef::Object { object_id }],
                solve_domain: vec![region],
                depends_on,
                activation,
                authored_state: "authored".to_string(),
                capability: "semantic_only".to_string(),
                source_path,
                presentation: pres,
                family_payload: serde_json::to_value(drive).expect("acoustic drive payload"),
            },
        )?;
    }

    for (index, iface) in scene.mechanical_interfaces.iter().enumerate() {
        let source_path = format!("/mechanical_interfaces/{index}");
        let iface_id = iface.id().to_string();
        let object_a = iface.object_a().to_string();
        let object_b = iface.object_b().to_string();
        let region_a = SceneRegionRef {
            object_id: object_a.clone(),
            region_id: None,
        };
        let region_b = SceneRegionRef {
            object_id: object_b.clone(),
            region_id: None,
        };
        validate_region(&region_a, &object_ids, scene, &source_path)?;
        validate_region(&region_b, &object_ids, scene, &source_path)?;
        let mut depends_on = Vec::new();
        let mut activation = PhysicsActivation::Active;
        for oid in [&object_a, &object_b] {
            if let Some(el_id) = elasticity_by_object.get(oid) {
                depends_on.push(el_id.clone());
                let dep_act = dependency_activation(PhysicsActivation::Active, el_id, &statuses);
                if dep_act != PhysicsActivation::Active {
                    activation = dep_act;
                }
            } else {
                activation = PhysicsActivation::Blocked;
            }
        }
        push_module(
            &mut modules,
            PhysicsModuleIR {
                id: iface_id.clone(),
                kind: "mechanical_interface".to_string(),
                applies_to: vec![
                    PhysicsScopeRef::Object {
                        object_id: object_a.clone(),
                    },
                    PhysicsScopeRef::Object {
                        object_id: object_b.clone(),
                    },
                ],
                solve_domain: vec![region_a, region_b],
                depends_on,
                activation,
                authored_state: "authored".to_string(),
                capability: "semantic_only".to_string(),
                source_path,
                presentation: presentation(
                    "schoenberg_linear_slip",
                    "Schoenberg linear-slip acoustic interface",
                ),
                family_payload: serde_json::to_value(iface).expect("mechanical interface payload"),
            },
        )?;
        let el_a = elasticity_by_object.get(&object_a).cloned();
        let el_b = elasticity_by_object.get(&object_b).cloned();
        if let (Some(src_el), Some(dst_el)) = (el_a.clone(), el_b) {
            edges.push(PhysicsEdgeIR {
                kind: "mechanical_interface_coupling".to_string(),
                source_id: src_el,
                target_id: dst_el,
                status: activation,
                reason: None,
            });
        } else {
            edges.push(PhysicsEdgeIR {
                kind: "mechanical_interface_coupling".to_string(),
                source_id: el_a.unwrap_or_else(|| format!("missing_elasticity:{object_a}")),
                target_id: iface_id,
                status: PhysicsActivation::Blocked,
                reason: None,
            });
        }
    }

    let mut tunnel_barrier_statuses = BTreeMap::new();
    for (index, record) in scene.tunnel_barriers.iter().enumerate() {
        let source_path = format!("/tunnel_barriers/{index}");
        match record {
            SceneTunnelBarrier::Known(tb) => {
                let applies_to =
                    validate_mtj_selector_scope(&tb.surface_selector, &object_ids, &source_path)?;
                let activation = if tb.enabled {
                    PhysicsActivation::Active
                } else {
                    PhysicsActivation::Inactive
                };
                tunnel_barrier_statuses.insert(tb.id.clone(), activation);
                push_module(
                    &mut modules,
                    PhysicsModuleIR {
                        id: tb.id.clone(),
                        kind: "tunnel_barrier".to_string(),
                        applies_to,
                        solve_domain: Vec::new(),
                        depends_on: Vec::new(),
                        activation,
                        authored_state: "authored".to_string(),
                        capability: "semantic_only".to_string(),
                        source_path,
                        presentation: presentation("tunnel_barrier", "MTJ tunnel barrier"),
                        family_payload: serde_json::to_value(tb).expect("tunnel barrier payload"),
                    },
                )?;
            }
            SceneTunnelBarrier::Unsupported(raw) => {
                let id = unsupported_id(&raw.payload, "unsupported_tunnel_barrier", &source_path);
                tunnel_barrier_statuses.insert(id.clone(), PhysicsActivation::Unsupported);
                push_module(
                    &mut modules,
                    unsupported_module(id, "tunnel_barrier", source_path, &raw.payload),
                )?;
            }
        }
    }

    for (index, record) in scene.exchange_bias_interfaces.iter().enumerate() {
        let source_path = format!("/exchange_bias_interfaces/{index}");
        match record {
            SceneExchangeBiasInterface::Known(eb) => {
                let applies_to =
                    validate_mtj_selector_scope(&eb.surface_selector, &object_ids, &source_path)?;
                let activation = if eb.enabled {
                    PhysicsActivation::Active
                } else {
                    PhysicsActivation::Inactive
                };
                push_module(
                    &mut modules,
                    PhysicsModuleIR {
                        id: eb.id.clone(),
                        kind: "exchange_bias".to_string(),
                        applies_to,
                        solve_domain: Vec::new(),
                        depends_on: Vec::new(),
                        activation,
                        authored_state: "authored".to_string(),
                        capability: "semantic_only".to_string(),
                        source_path,
                        presentation: presentation("exchange_bias", "Interfacial exchange bias"),
                        family_payload: serde_json::to_value(eb).expect("exchange bias payload"),
                    },
                )?;
            }
            SceneExchangeBiasInterface::Unsupported(raw) => {
                let id = unsupported_id(&raw.payload, "unsupported_exchange_bias", &source_path);
                push_module(
                    &mut modules,
                    unsupported_module(id, "exchange_bias", source_path, &raw.payload),
                )?;
            }
        }
    }

    for (index, record) in scene.interfacial_anisotropies.iter().enumerate() {
        let source_path = format!("/interfacial_anisotropies/{index}");
        match record {
            SceneInterfacialAnisotropy::Known(ipma) => {
                let applies_to =
                    validate_mtj_selector_scope(&ipma.surface_selector, &object_ids, &source_path)?;
                let own_activation = if ipma.enabled {
                    PhysicsActivation::Active
                } else {
                    PhysicsActivation::Inactive
                };
                let (depends_on, activation) = match ipma.tunnel_barrier_id.as_deref() {
                    Some(tb_id) if !tb_id.trim().is_empty() => {
                        let dep_activation = dependency_activation(
                            own_activation,
                            tb_id,
                            &tunnel_barrier_statuses,
                        );
                        edges.push(PhysicsEdgeIR {
                            kind: "interfacial_anisotropy_to_tunnel_barrier".to_string(),
                            source_id: ipma.id.clone(),
                            target_id: tb_id.to_string(),
                            status: dep_activation,
                            reason: (dep_activation == PhysicsActivation::Blocked)
                                .then(|| "ipma_requires_tunnel_barrier".to_string()),
                        });
                        (vec![tb_id.to_string()], dep_activation)
                    }
                    _ => (Vec::new(), own_activation),
                };
                push_module(
                    &mut modules,
                    PhysicsModuleIR {
                        id: ipma.id.clone(),
                        kind: "interfacial_anisotropy".to_string(),
                        applies_to,
                        solve_domain: Vec::new(),
                        depends_on,
                        activation,
                        authored_state: "authored".to_string(),
                        capability: "semantic_only".to_string(),
                        source_path,
                        presentation: presentation(
                            "interfacial_anisotropy",
                            "Interfacial PMA & VCMA",
                        ),
                        family_payload: serde_json::to_value(ipma)
                            .expect("interfacial anisotropy payload"),
                    },
                )?;
            }
            SceneInterfacialAnisotropy::Unsupported(raw) => {
                let id = unsupported_id(
                    &raw.payload,
                    "unsupported_interfacial_anisotropy",
                    &source_path,
                );
                push_module(
                    &mut modules,
                    unsupported_module(id, "interfacial_anisotropy", source_path, &raw.payload),
                )?;
            }
        }
    }

    for (index, record) in scene.external_circuits.iter().enumerate() {
        let source_path = format!("/external_circuits/{index}");
        match record {
            SceneExternalCircuit::Known(circ) => {
                let own_activation = if circ.enabled {
                    PhysicsActivation::Active
                } else {
                    PhysicsActivation::Inactive
                };
                let (depends_on, activation) = if !circ.tunnel_barrier_id.trim().is_empty() {
                    let dep_activation = dependency_activation(
                        own_activation,
                        &circ.tunnel_barrier_id,
                        &tunnel_barrier_statuses,
                    );
                    edges.push(PhysicsEdgeIR {
                        kind: "circuit_to_tunnel_barrier".to_string(),
                        source_id: circ.id.clone(),
                        target_id: circ.tunnel_barrier_id.clone(),
                        status: dep_activation,
                        reason: (dep_activation == PhysicsActivation::Blocked)
                            .then(|| "circuit_requires_tunnel_barrier".to_string()),
                    });
                    (vec![circ.tunnel_barrier_id.clone()], dep_activation)
                } else {
                    (Vec::new(), PhysicsActivation::Blocked)
                };
                push_module(
                    &mut modules,
                    PhysicsModuleIR {
                        id: circ.id.clone(),
                        kind: "external_circuit".to_string(),
                        applies_to: vec![PhysicsScopeRef::Global],
                        solve_domain: Vec::new(),
                        depends_on,
                        activation,
                        authored_state: "authored".to_string(),
                        capability: "semantic_only".to_string(),
                        source_path,
                        presentation: presentation("external_circuit", "External MTJ circuit"),
                        family_payload: serde_json::to_value(circ)
                            .expect("external circuit payload"),
                    },
                )?;
            }
            SceneExternalCircuit::Unsupported(raw) => {
                let id = unsupported_id(&raw.payload, "unsupported_external_circuit", &source_path);
                push_module(
                    &mut modules,
                    unsupported_module(id, "external_circuit", source_path, &raw.payload),
                )?;
            }
        }
    }

    modules.sort_by(|left, right| module_sort_key(left).cmp(&module_sort_key(right)));
    edges.sort_by(|left, right| {
        (&left.kind, &left.source_id, &left.target_id).cmp(&(
            &right.kind,
            &right.source_id,
            &right.target_id,
        ))
    });
    Ok(PhysicsGraphIR {
        schema_version: "physics_graph.v1".to_string(),
        scene_revision: scene.revision,
        objects,
        modules,
        edges,
    })
}

fn normalize_auxiliary_objects(
    scene: &SceneDocument,
) -> Result<Vec<PhysicsObjectIR>, PhysicsGraphError> {
    let mut object_ids = BTreeSet::new();
    let mut geometry_owners = BTreeMap::new();
    let magnetic_aliases = scene
        .objects
        .iter()
        .filter(|object| object.role == "magnet")
        .map(|object| crate::adapters::builder_geometry_name_for_object(object))
        .collect::<BTreeSet<_>>();
    let fail = |id: &str, reason: String| PhysicsGraphError::InvalidObjectBinding {
        object_id: id.to_string(),
        reason,
    };
    let mut objects = Vec::new();
    for object in &scene.objects {
        if object.id.trim().is_empty() || !object_ids.insert(object.id.as_str()) {
            return Err(fail(
                &object.id,
                "empty or duplicate immutable object ID".to_string(),
            ));
        }
        if object.id.trim() != object.id {
            return Err(fail(
                &object.id,
                "immutable object ID must not contain surrounding whitespace".to_string(),
            ));
        }
        let label = crate::adapters::builder_geometry_name_for_object(object);
        let geometry_id = object.geometry.geometry_name.clone().unwrap_or_else(|| {
            if object.role == "magnet" { format!("{label}_geom") } else { label.clone() }
        });
        if geometry_owners
            .insert(geometry_id.clone(), object.id.as_str())
            .is_some()
        {
            return Err(fail(
                &object.id,
                format!("ambiguous geometry name '{geometry_id}'"),
            ));
        }
        if object.role == "magnet" {
            continue;
        }
        if magnetic_aliases.contains(&object.id) {
            return Err(fail(
                &object.id,
                "auxiliary ID conflicts with a magnetic name alias".to_string(),
            ));
        }
        let object_type = match object.role.as_str() {
            "geometry" => PhysicsObjectTypeIR::Geometry,
            "solid" => PhysicsObjectTypeIR::Solid,
            "conductor" => PhysicsObjectTypeIR::Conductor,
            "electrode" => PhysicsObjectTypeIR::Electrode,
            "antenna" => PhysicsObjectTypeIR::Antenna,
            role => {
                return Err(fail(
                    &object.id,
                    format!("unsupported auxiliary presentation type '{role}'"),
                ));
            }
        };
        objects.push(PhysicsObjectIR::new(
            &object.id,
            &label,
            object_type,
            &geometry_id,
        ));
    }
    objects.sort_by(|left, right| {
        (&left.geometry_id, &left.object_id).cmp(&(&right.geometry_id, &right.object_id))
    });
    Ok(objects)
}

fn current_solve_domain(current: &crate::KnownSceneCurrentTransport) -> Vec<SceneRegionRef> {
    if !current.domain.is_empty() {
        return current.domain.clone();
    }
    current
        .solve_region
        .as_ref()
        .map(|object_id| {
            vec![SceneRegionRef {
                object_id: object_id.clone(),
                region_id: None,
            }]
        })
        .unwrap_or_default()
}

fn push_module(
    modules: &mut Vec<PhysicsModuleIR>,
    module: PhysicsModuleIR,
) -> Result<(), PhysicsGraphError> {
    if modules.iter().any(|existing| existing.id == module.id) {
        return Err(PhysicsGraphError::DuplicateModuleId(module.id));
    }
    modules.push(module);
    Ok(())
}

fn module_sort_key(module: &PhysicsModuleIR) -> (u8, &str) {
    let rank = match module.kind.as_str() {
        "current_transport" => 0,
        "spin_transport" => 1,
        "spin_interface" => 2,
        "spin_torque" => 3,
        "oersted_field" => 4,
        "regional_field_drive" => 5,
        "external_field" => 6,
        "elasticity" => 7,
        "magnetoelastic" => 8,
        "acoustic_drive" => 9,
        "tunnel_barrier" => 10,
        "exchange_bias" => 11,
        "interfacial_anisotropy" => 12,
        "external_circuit" => 13,
        _ => 14,
    };
    (rank, module.id.as_str())
}

fn module_statuses(modules: &[PhysicsModuleIR]) -> BTreeMap<String, PhysicsActivation> {
    modules
        .iter()
        .map(|module| (module.id.clone(), module.activation))
        .collect()
}

fn dependency_activation(
    own: PhysicsActivation,
    dependency: &str,
    statuses: &BTreeMap<String, PhysicsActivation>,
) -> PhysicsActivation {
    match statuses.get(dependency) {
        None => PhysicsActivation::Blocked,
        Some(PhysicsActivation::Active | PhysicsActivation::Configured) => own,
        Some(PhysicsActivation::Inactive) => PhysicsActivation::Inactive,
        Some(
            PhysicsActivation::Blocked
            | PhysicsActivation::Unsupported
            | PhysicsActivation::Unresolved,
        ) => PhysicsActivation::Blocked,
    }
}

fn current_activation(
    density: Option<[f64; 3]>,
    model: crate::CurrentTransportModel,
) -> PhysicsActivation {
    match model {
        crate::CurrentTransportModel::OhmicPoisson
        | crate::CurrentTransportModel::MagnetoresistivePoisson => PhysicsActivation::Active,
        crate::CurrentTransportModel::PrescribedDensity => match density {
            Some(values) if values.iter().all(|value| *value == 0.0) => PhysicsActivation::Inactive,
            Some(_) => PhysicsActivation::Active,
            None => PhysicsActivation::Configured,
        },
    }
}

fn presentation(family: &str, label: &str) -> PhysicsModulePresentation {
    PhysicsModulePresentation {
        family: family.to_string(),
        label: label.to_string(),
    }
}

fn unsupported_presentation() -> PhysicsModulePresentation {
    presentation("unsupported", "Unsupported physics record")
}

fn current_presentation(model: crate::CurrentTransportModel) -> PhysicsModulePresentation {
    match model {
        crate::CurrentTransportModel::PrescribedDensity => {
            presentation("prescribed_density", "Prescribed current density")
        }
        crate::CurrentTransportModel::OhmicPoisson => {
            presentation("ohmic_poisson", "Ohmic current transport")
        }
        crate::CurrentTransportModel::MagnetoresistivePoisson => presentation(
            "magnetoresistive_poisson",
            "Magnetoresistive current transport",
        ),
    }
}

fn spin_transport_presentation(mode: crate::SceneSpinTransportMode) -> PhysicsModulePresentation {
    match mode {
        crate::SceneSpinTransportMode::Steady => presentation("steady", "Steady spin transport"),
        crate::SceneSpinTransportMode::Transient => {
            presentation("transient", "Transient spin transport")
        }
    }
}

fn interface_presentation(interface: &SceneSpinInterface) -> PhysicsModulePresentation {
    match interface {
        SceneSpinInterface::Transparent { .. } => {
            presentation("transparent", "Transparent spin interface")
        }
        SceneSpinInterface::MixingConductance { .. } => {
            presentation("mixing_conductance", "Spin-mixing interface")
        }
    }
}

fn torque_presentation(torque: &KnownSceneSpinTorque) -> PhysicsModulePresentation {
    match torque {
        KnownSceneSpinTorque::Slonczewski { .. } => presentation("slonczewski", "Slonczewski STT"),
        KnownSceneSpinTorque::ZhangLi { .. } => presentation("zhang_li", "Zhang–Li STT"),
        KnownSceneSpinTorque::PrescribedSot { .. } => {
            presentation("prescribed_sot", "Prescribed SOT")
        }
        KnownSceneSpinTorque::DriftDiffusionSpinTorque { .. } => {
            presentation("drift_diffusion_spin_torque", "Drift-diffusion spin torque")
        }
    }
}

fn oersted_presentation(field: &KnownSceneOerstedField) -> PhysicsModulePresentation {
    match field {
        KnownSceneOerstedField::OerstedCylinder { .. } => {
            presentation("analytic_cylinder", "Analytic cylindrical Oersted field")
        }
        KnownSceneOerstedField::OerstedField { .. } => presentation(
            "from_current_solution",
            "Oersted field from current solution",
        ),
    }
}

fn scope_from_domain(domain: &[SceneRegionRef]) -> Vec<PhysicsScopeRef> {
    if domain.is_empty() {
        return vec![PhysicsScopeRef::Global];
    }
    let mut objects = BTreeSet::new();
    for region in domain {
        objects.insert(region.object_id.clone());
    }
    if objects.len() > 1 {
        return vec![PhysicsScopeRef::CrossObject {
            object_ids: objects.into_iter().collect(),
        }];
    }
    domain
        .iter()
        .map(|region| match &region.region_id {
            Some(region_id) => PhysicsScopeRef::Region {
                object_id: region.object_id.clone(),
                region_id: region_id.clone(),
            },
            None => PhysicsScopeRef::Object {
                object_id: region.object_id.clone(),
            },
        })
        .collect()
}

fn scope_domain(scope: &PhysicsScopeRef) -> Vec<SceneRegionRef> {
    match scope {
        PhysicsScopeRef::Object { object_id } => vec![SceneRegionRef {
            object_id: object_id.clone(),
            region_id: None,
        }],
        PhysicsScopeRef::Region {
            object_id,
            region_id,
        } => vec![SceneRegionRef {
            object_id: object_id.clone(),
            region_id: Some(region_id.clone()),
        }],
        PhysicsScopeRef::Interface { side_a, side_b } => vec![side_a.clone(), side_b.clone()],
        PhysicsScopeRef::CrossObject { object_ids } => object_ids
            .iter()
            .map(|object_id| SceneRegionRef {
                object_id: object_id.clone(),
                region_id: None,
            })
            .collect(),
        PhysicsScopeRef::Global | PhysicsScopeRef::Unresolved { .. } => Vec::new(),
    }
}

fn validate_domain(
    domain: &[SceneRegionRef],
    object_ids: &BTreeSet<&str>,
    scene: &SceneDocument,
    source_path: &str,
) -> Result<Vec<SceneRegionRef>, PhysicsGraphError> {
    for region in domain {
        validate_region(region, object_ids, scene, source_path)?;
    }
    Ok(domain.to_vec())
}

fn validate_region(
    region: &SceneRegionRef,
    object_ids: &BTreeSet<&str>,
    scene: &SceneDocument,
    source_path: &str,
) -> Result<(), PhysicsGraphError> {
    if !object_ids.contains(region.object_id.as_str()) {
        return Err(PhysicsGraphError::MissingObject {
            object_id: region.object_id.clone(),
            source_path: source_path.to_string(),
        });
    }
    if let Some(region_id) = &region.region_id {
        let object = scene
            .objects
            .iter()
            .find(|object| object.id == region.object_id)
            .unwrap();
        let exists = object
            .regions
            .iter()
            .any(|item| item.region_id == *region_id)
            || object
                .allocated_region_ids
                .iter()
                .any(|item| item == region_id);
        if !exists {
            return Err(PhysicsGraphError::MissingRegion {
                object_id: region.object_id.clone(),
                region_id: region_id.clone(),
                source_path: source_path.to_string(),
            });
        }
    }
    Ok(())
}

fn interface_module(
    interface: &SceneSpinInterface,
    object_ids: &BTreeSet<&str>,
    scene: &SceneDocument,
    source_path: &str,
) -> Result<(String, PhysicsScopeRef, Vec<SceneRegionRef>), PhysicsGraphError> {
    let (id, side_a, side_b) = match interface {
        SceneSpinInterface::Transparent {
            id, side_a, side_b, ..
        }
        | SceneSpinInterface::MixingConductance {
            id,
            normal_side: side_a,
            ferromagnet_side: side_b,
            ..
        } => (id.clone(), side_a.clone(), side_b.clone()),
    };
    validate_region(&side_a, object_ids, scene, source_path)?;
    validate_region(&side_b, object_ids, scene, source_path)?;
    let mut ids = BTreeSet::new();
    ids.insert(side_a.object_id.clone());
    ids.insert(side_b.object_id.clone());
    Ok((
        id,
        PhysicsScopeRef::CrossObject {
            object_ids: ids.into_iter().collect(),
        },
        vec![side_a, side_b],
    ))
}

fn field_scope(
    target: &FieldTargetIR,
    object_ids: &BTreeSet<&str>,
    scene: &SceneDocument,
    source_path: &str,
) -> Result<PhysicsScopeRef, PhysicsGraphError> {
    let scope = match target {
        FieldTargetIR::Global {} => PhysicsScopeRef::Global,
        FieldTargetIR::Object { object_id } => PhysicsScopeRef::Object {
            object_id: object_id.clone(),
        },
        FieldTargetIR::Region {
            object_id,
            region_id,
        } => PhysicsScopeRef::Region {
            object_id: object_id.clone(),
            region_id: region_id.clone(),
        },
    };
    for region in scope_domain(&scope) {
        validate_region(&region, object_ids, scene, source_path)?;
    }
    Ok(scope)
}

fn torque_scope_and_source(torque: &KnownSceneSpinTorque) -> (PhysicsScopeRef, Option<String>) {
    match torque {
        KnownSceneSpinTorque::Slonczewski {
            target,
            current_source,
            ..
        } => (
            target
                .as_ref()
                .map(region_scope)
                .unwrap_or(PhysicsScopeRef::Global),
            current_source.clone(),
        ),
        KnownSceneSpinTorque::ZhangLi {
            target,
            current_source,
            ..
        } => (
            target
                .as_ref()
                .map(region_scope)
                .unwrap_or(PhysicsScopeRef::Global),
            current_source.clone(),
        ),
        KnownSceneSpinTorque::PrescribedSot { target, drive, .. } => {
            let source = match drive {
                crate::ScenePrescribedSotDrive::VectorCurrentSource {
                    current_source_id, ..
                }
                | crate::ScenePrescribedSotDrive::LegacyCurrentSourceNorm { current_source_id } => {
                    Some(current_source_id.clone())
                }
                _ => None,
            };
            (
                target
                    .as_ref()
                    .map(region_scope)
                    .unwrap_or(PhysicsScopeRef::Global),
                source,
            )
        }
        KnownSceneSpinTorque::DriftDiffusionSpinTorque {
            target, solve_id, ..
        } => (region_scope(target), Some(solve_id.clone())),
    }
}

fn region_scope(region: &SceneRegionRef) -> PhysicsScopeRef {
    match &region.region_id {
        Some(region_id) => PhysicsScopeRef::Region {
            object_id: region.object_id.clone(),
            region_id: region_id.clone(),
        },
        None => PhysicsScopeRef::Object {
            object_id: region.object_id.clone(),
        },
    }
}

fn oersted_details(
    field: &KnownSceneOerstedField,
) -> (String, Option<String>, PhysicsScopeRef, Value) {
    match field {
        KnownSceneOerstedField::OerstedCylinder { id, .. } => (
            id.clone(),
            None,
            PhysicsScopeRef::Global,
            serde_json::to_value(field).expect("Oersted cylinder payload"),
        ),
        KnownSceneOerstedField::OerstedField { id, source, .. } => (
            id.clone(),
            Some(source.clone()),
            PhysicsScopeRef::Global,
            serde_json::to_value(field).expect("Oersted payload"),
        ),
    }
}

fn validate_mtj_selector_scope(
    selector: &SceneSurfaceSelector,
    object_ids: &BTreeSet<&str>,
    source_path: &str,
) -> Result<Vec<PhysicsScopeRef>, PhysicsGraphError> {
    let referenced = selector.referenced_object_ids();
    for oid in &referenced {
        if !object_ids.contains(oid) {
            return Err(PhysicsGraphError::MissingObject {
                object_id: (*oid).to_string(),
                source_path: source_path.to_string(),
            });
        }
    }
    let scope = match referenced.as_slice() {
        [single] => vec![PhysicsScopeRef::Object {
            object_id: (*single).to_string(),
        }],
        _ => vec![PhysicsScopeRef::CrossObject {
            object_ids: referenced.into_iter().map(str::to_string).collect(),
        }],
    };
    Ok(scope)
}

fn unsupported_id(payload: &BTreeMap<String, Value>, prefix: &str, source_path: &str) -> String {
    payload
        .get("id")
        .or_else(|| payload.get("name"))
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| format!("{prefix}:{source_path}"))
}

fn unsupported_module(
    id: String,
    kind: &str,
    source_path: String,
    payload: &BTreeMap<String, Value>,
) -> PhysicsModuleIR {
    PhysicsModuleIR {
        id,
        kind: kind.to_string(),
        applies_to: vec![PhysicsScopeRef::Unresolved {
            reason: "unknown authoring record".to_string(),
            source_path: source_path.clone(),
        }],
        solve_domain: Vec::new(),
        depends_on: Vec::new(),
        activation: PhysicsActivation::Unsupported,
        authored_state: "preserved".to_string(),
        capability: "semantic_only".to_string(),
        source_path,
        presentation: unsupported_presentation(),
        family_payload: Value::Object(payload.clone().into_iter().collect()),
    }
}
