use fullmag_ir::{GeometryEntryIR, WoodpileSpecIR};
use serde_json::json;

#[test]
fn woodpile_ir_preserves_flat_canonical_parameters_and_validates_contact() {
    let document = json!({
        "kind": "woodpile", "name": "stack", "layers": 2, "rods_per_layer": 3,
        "length": 3e-7, "radius": 3e-8, "half_height": 1e-8, "pitch": 9e-8,
        "axis_spacing": 1.8e-8, "shell_thickness": 0.0, "stagger": 0.0, "mode": "union"
    });
    let entry: GeometryEntryIR = serde_json::from_value(document.clone()).unwrap();
    assert_eq!(entry.name(), "stack");
    assert_eq!(serde_json::to_value(&entry).unwrap(), document);
    let GeometryEntryIR::Woodpile { mut spec, .. } = entry else { panic!("wrong geometry") };
    assert_eq!(spec, WoodpileSpecIR::default());
    spec.validate_topology().unwrap();
    spec.axis_spacing = 2.0 * spec.half_height;
    spec.validate_parameters().unwrap();
    assert!(spec.validate_topology().unwrap_err().contains("tangent"));
    spec.axis_spacing = 1.8e-8;
    spec.shell_thickness = 1e-9;
    assert!(spec.validate_topology().unwrap_err().contains("inner"));
}

#[test]
fn woodpile_named_boolean_leaf_keeps_metadata_out_of_its_numeric_spec() {
    let params = json!({"name":"layer_2_30", "layers":1, "rods_per_layer":4});
    let spec = WoodpileSpecIR::from_parameters(&params).unwrap();
    assert_eq!((spec.layers, spec.rods_per_layer), (1, 4));
    assert_eq!(params["name"], "layer_2_30");
    for invalid in [json!({"name":null}), json!({"name":42}), json!({"name":" "}),
                    json!({"name":"layer", "raduis":1e-8})] {
        assert!(WoodpileSpecIR::from_parameters(&invalid).is_err(), "{invalid}");
    }
    assert!(serde_json::from_value::<WoodpileSpecIR>(params).is_err());
}

#[test]
fn woodpile_geometry_rejects_nonphysical_parameters_and_double_ownership() {
    for params in [
        json!({"layers": 0}), json!({"rods_per_layer": 0}), json!({"length": 5e-8}),
        json!({"layers": 834, "rods_per_layer": 3}), json!({"length": 242e-9}),
        json!({"pitch": 5e-8}), json!({"half_height": 0.0}), json!({"shell_thickness": 4e-9}),
        json!({"layers": 3, "axis_spacing": 1e-8}), json!({"layers": 4, "stagger": 5e-8}),
        json!({"mode": "separate"}), json!({"radius": -1e-8}),
    ] {
        let spec: WoodpileSpecIR = serde_json::from_value(params.clone()).unwrap();
        assert!(spec.validate_topology().is_err(), "{params}");
    }
    for params in [json!({"layers": 1.5}), json!({"mode": "glue"}), json!({"raduis": 1e-8})] {
        assert!(serde_json::from_value::<WoodpileSpecIR>(params).is_err());
    }
    for params in [json!({"mode": "partition"}), json!({"mode": "separate", "axis_spacing": 3e-8})] {
        serde_json::from_value::<WoodpileSpecIR>(params).unwrap().validate_topology().unwrap();
    }
}
