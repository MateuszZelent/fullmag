//! Authoring describes who resolves the pair, without asserting that any execution
//! plan (potentially from a different scene revision) has certified its geometry.
use fullmag_authoring::{
    SceneCoupling, SceneCouplingEndpoint, SceneCouplingKind, SceneCouplingParameters, SceneDocument,
};

pub(super) fn planner_managed_pair(scene: &SceneDocument, coupling: &SceneCoupling) -> bool {
    if coupling.kind != SceneCouplingKind::InterlayerExchange {
        return false;
    }
    let (
        SceneCouplingEndpoint::Surface {
            object: a,
            selector: first,
        },
        SceneCouplingEndpoint::Surface {
            object: b,
            selector: second,
        },
    ) = (&coupling.source, &coupling.target)
    else {
        return false;
    };
    let surface = |id: &str, selector: &str| {
        let face = selector.trim().to_ascii_lowercase();
        (matches!(face.as_str(), "top" | "bottom" | "auto_facing")
            || face
                .strip_prefix("marker:")
                .is_some_and(|s| !s.trim().is_empty()))
            && scene
                .objects
                .iter()
                .any(|o| o.id == id && o.role == "magnet")
    };
    if a == b || !surface(a, first) || !surface(b, second) {
        return false;
    }
    let conductor = |id: &str| {
        let mut objects = scene.objects.iter().filter(|o| o.id == id);
        matches!(objects.next(), Some(obj) if obj.role == "conductor") && objects.next().is_none()
    };
    match &coupling.parameters {
        SceneCouplingParameters::InterlayerExchangeTable { binding, law } => {
            law.validate_binding(binding, conductor).is_ok()
        }
        SceneCouplingParameters::InterlayerExchange {
            binding: Some(binding),
            j1,
            j2,
        } => {
            j1.is_finite()
                && j2.is_none_or(f64::is_finite)
                && binding.validate_conductor(*j2, conductor).is_ok()
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schemas::authoring::CouplingResource;
    use serde_json::json;

    fn scene() -> SceneDocument {
        let mut scene = SceneDocument::default();
        for (id, role) in [
            ("lower", "magnet"),
            ("upper", "magnet"),
            ("nm", "conductor"),
        ] {
            scene.objects.push(
                serde_json::from_value(json!({
                    "id": id, "name": id, "role": role, "material_ref": "mat:body",
                    "geometry": {"geometry_kind":"box","geometry_params":{"size":[1e-8,1e-8,1e-9]}}
                }))
                .unwrap(),
            );
        }
        scene.couplings = serde_json::from_value(json!([{
            "coupling_id":"iec", "kind":"interlayer_exchange",
            "source":{"kind":"surface","object":"lower","selector":"auto_facing"},
            "target":{"kind":"surface","object":"upper","selector":"bottom"},
            "parameters":{
                "kind":"interlayer_exchange_table",
                "binding":{"version":"table_iec.v1","requested_kind":"interlayer_exchange",
                           "spacer":{"object_id":"nm","material":"Ru"}},
                "law":{"version":"iec_table.v1","series_id":"test","material":"Ru",
                       "stack":"FM/Ru/FM","source":"test","conditions":"synthetic",
                       "thickness_unit":"m","energy_unit":"J/m2","interpolation":"linear",
                       "points":[{"d_m":0.6e-9,"j1":-5e-4,"j2":0.0},
                                 {"d_m":1.0e-9,"j1":5e-4,"j2":1e-4}]}
            }
        }]))
        .unwrap();
        scene
    }

    fn resource(scene: &SceneDocument) -> CouplingResource {
        super::super::authored_coupling_resources(scene, None, None)
            .pop()
            .unwrap()
    }

    #[test]
    fn authoring_coupling_iec_pair_does_not_require_generic_fem_mesh_preview() {
        let mut scene = scene();
        let table = resource(&scene);
        assert!(table.blocker_reason.is_none());
        assert_eq!(table.realization_status.as_deref(), Some("planner_managed"));
        assert_eq!(table.source_resolution.status, "planner_managed");
        assert_eq!(table.target_resolution.status, "planner_managed");
        assert_eq!(
            table.source_resolution.selector.as_deref(),
            Some("auto_facing")
        );
        assert!(table.source_resolution.resolved_face_count.is_none());
        scene.couplings[0].parameters = serde_json::from_value(json!({
            "kind":"interlayer_exchange","j1":-1e-3,"j2":0.0,
            "binding":{"version":"constant_iec.v1","requested_kind":"rkky"}
        }))
        .unwrap();
        assert!(resource(&scene).blocker_reason.is_none());
    }

    #[test]
    fn authoring_coupling_iec_invalid_pairs_stay_blocked() {
        let mut invalid = scene();
        if let SceneCouplingParameters::InterlayerExchangeTable { law, .. } =
            &mut invalid.couplings[0].parameters
        {
            law.points.reverse();
        }
        assert!(resource(&invalid).blocker_reason.is_some());
        let mut missing = scene();
        missing.objects.pop();
        assert!(resource(&missing).blocker_reason.is_some());
        let mut side = scene();
        if let SceneCouplingEndpoint::Surface { selector, .. } = &mut side.couplings[0].target {
            *selector = "left".to_string();
        }
        assert!(resource(&side).blocker_reason.is_some());
        side.couplings[0].enabled = false;
        assert!(resource(&side).blocker_reason.is_none());
    }
}
