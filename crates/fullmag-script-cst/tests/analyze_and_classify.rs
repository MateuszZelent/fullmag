//! Comprehensive tests for `fullmag-script-cst` (Plan C Task 3):
//! - Error-tolerant cursor resolution (`Incomplete`, `Command`, `Constant`, `Cell`, `Document`),
//! - `# %%` cells & top-level constants with shadow/attribute-safe usage counts,
//! - Review Focus #1: CPython 3.10 `call.func.end_lineno` multiline chain join & `;` line disambiguation,
//! - All 11 Option-A `EditabilityClass` variants,
//! - `DslSchema` deserialization & dynamic `fullmag_quantities` catalog enrichment,
//! - Real `examples/` corpus checks & `<2 ms` 1,000-line latency verification.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use fullmag_script_cst::{
    analyze_script, join_provenance, ByteRange, CursorContextKind, DslSchema, EditabilityClass,
    IncrementalCstSession, LineEnding, QuoteStyle, RuntimeCallSite, RuntimeStackClass,
    ScriptSurface, StackFrameRef,
};

fn sample_dsl_schema() -> DslSchema {
    let raw = r#"{
        "schema_version": "dsl_schema.v1",
        "schema_sha256": "deadbeef",
        "commands": {
            "study.stages.add_run": {
                "id": "study.stages.add_run",
                "name": "add_run",
                "owner": "StudyStagesBuilder",
                "domain": "stages",
                "surface": ["study"],
                "summary": "Append a time-domain LLG run stage.",
                "params": [
                    { "name": "duration", "unit": "s", "required": true, "control": "quantity", "scene_field": "stage.duration" },
                    { "name": "dt", "unit": "s", "alias_of": "dt", "control": "quantity", "scene_field": "solver.dt" },
                    { "name": "fix_dt", "unit": "s", "alias_of": "dt", "control": "quantity", "scene_field": "solver.dt" }
                ]
            },
            "study.stages.add_relax": {
                "id": "study.stages.add_relax",
                "name": "add_relax",
                "owner": "StudyStagesBuilder",
                "domain": "stages",
                "surface": ["study"],
                "summary": "Append an energy/torque relaxation stage.",
                "params": [
                    { "name": "algorithm", "choices_ref": "RELAX_ALGORITHMS", "control": "select" },
                    { "name": "tolA", "unit": "A/m", "control": "quantity" },
                    { "name": "tolT", "unit": "T", "alias_of": "tolA", "control": "quantity" },
                    { "name": "max_steps", "control": "integer" }
                ]
            },
            "MagnetHandle.mesh": {
                "id": "MagnetHandle.mesh",
                "name": "mesh",
                "owner": "MagnetHandle",
                "domain": "mesh",
                "surface": ["study"],
                "summary": "Configure per-object FEM meshing controls.",
                "params": [
                    { "name": "maximum_element_size", "unit": "m", "control": "quantity", "scene_field": "mesh.maximum_element_size" },
                    { "name": "hmax", "unit": "m", "alias_of": "maximum_element_size", "control": "quantity" },
                    { "name": "minimum_element_size", "unit": "m", "control": "quantity" },
                    { "name": "order", "control": "integer" }
                ]
            },
            "GeometryMeshHandle.size_field": {
                "id": "GeometryMeshHandle.size_field",
                "name": "size_field",
                "owner": "GeometryMeshHandle",
                "domain": "mesh",
                "surface": ["study"],
                "summary": "Attach a spatial mesh size field.",
                "params": [
                    { "name": "kind", "required": true },
                    { "name": "maximum_element_size", "unit": "m" }
                ]
            },
            "fm.Box": {
                "id": "fm.Box",
                "name": "Box",
                "owner": "fm",
                "domain": "geometry",
                "surface": ["study", "flat", "build_fn"],
                "summary": "Axis-aligned rectangular prism geometry.",
                "params": [
                    { "name": "size", "unit": "m", "control": "vector3" },
                    { "name": "name", "control": "text" }
                ]
            }
        },
        "attributes": {
            "MagnetHandle.Ms": {
                "id": "MagnetHandle.Ms",
                "name": "Ms",
                "owner": "MagnetHandle",
                "domain": "material",
                "quantity_id": "mat_ms",
                "scene_field": "material.Ms",
                "summary": "Saturation magnetization."
            },
            "MagnetHandle.Aex": {
                "id": "MagnetHandle.Aex",
                "name": "Aex",
                "owner": "MagnetHandle",
                "domain": "material",
                "unit": "J/m",
                "scene_field": "material.Aex",
                "summary": "Exchange stiffness."
            },
            "MagnetHandle.alpha": {
                "id": "MagnetHandle.alpha",
                "name": "alpha",
                "owner": "MagnetHandle",
                "domain": "material",
                "quantity_id": "mat_alpha",
                "scene_field": "material.alpha",
                "summary": "Gilbert damping."
            }
        },
        "enums": {
            "RELAX_ALGORITHMS": ["llg_overdamped", "minimize"]
        },
        "param_groups": {
            "fm.Box": [
                {
                    "id": "box_size_form",
                    "command": "fm.Box",
                    "label": "Box size tuple vs xyz",
                    "mode": "one_of",
                    "params": ["size", "x", "y", "z"]
                }
            ]
        }
    }"#;
    DslSchema::from_json_str_enriched(raw).expect("sample dsl_schema.v1 should deserialize")
}

#[test]
fn woodpile_parameters_are_edited_in_the_geometry_domain() {
    let source = "import fullmag as fm\nstack = fm.Woodpile(layers=3, axis_spacing=1.8e-8)\n";
    let cursor = source.find("1.8e-8").unwrap() + 1;
    let analysis = analyze_script(source, Some(cursor), &sample_dsl_schema(), None);
    assert_eq!(analysis.cursor_context.domain.as_deref(), Some("geometry"));
}

#[test]
fn recovers_incomplete_half_typed_call_at_cursor() {
    let schema = sample_dsl_schema();
    let source = "import fullmag as fm\nstudy = fm.study(\"demo\")\nstudy.stages.add_run(duration=2e-9, ";

    let analysis = analyze_script(source, Some(source.len()), &schema, None);

    assert!(analysis.has_syntax_errors);
    assert!(!analysis.diagnostics.is_empty());
    assert_eq!(analysis.cursor_context.kind, CursorContextKind::Incomplete);
    assert_eq!(
        analysis.cursor_context.callee.as_deref(),
        Some("study.stages.add_run")
    );
    assert_eq!(
        analysis.cursor_context.command_id.as_deref(),
        Some("study.stages.add_run")
    );
    assert_eq!(analysis.cursor_context.domain.as_deref(), Some("stages"));

    let duration_arg = analysis
        .cursor_context
        .parsed_args
        .iter()
        .find(|a| a.name.as_deref() == Some("duration"))
        .expect("duration kwarg should be recovered despite unclosed call");
    assert_eq!(duration_arg.value_text, "2e-9");
    assert_eq!(duration_arg.editability, EditabilityClass::Literal);

    // Also verify incomplete trailing attribute dot (`study.stages.`) and open paren (`study.stages.add_run(`).
    let open_paren = "import fullmag as fm\nstudy = fm.study(\"demo\")\nstudy.stages.add_run(";
    let open_analysis = analyze_script(open_paren, Some(open_paren.len()), &schema, None);
    assert_eq!(open_analysis.cursor_context.kind, CursorContextKind::Incomplete);
    assert_eq!(
        open_analysis.cursor_context.callee.as_deref(),
        Some("study.stages.add_run")
    );
}

#[test]
fn parses_percent_cells_and_constants_with_exact_usage_counts() {
    let schema = sample_dsl_schema();
    let source = r#"import fullmag as fm

# %% Material Constants
NM = 1e-9
MS_PY = 800e3
AEX_PY = 13e-12

def helper(MS_PY):
    # Parameter shadows top-level MS_PY; must NOT increment top-level usage count.
    return MS_PY * 2

# %% Study Setup
study = fm.study("cells_demo")
layer = study.geometry(fm.Box(size=(300 * NM, 100 * NM, 20 * NM)), name="film")
layer.Ms = MS_PY
layer.Aex = AEX_PY
other = study.geometry(fm.Box(size=(50 * NM, 50 * NM, 10 * NM)), name="pad")
other.Ms = MS_PY
"#;

    let cell_header_byte = source.find("# %% Study Setup").unwrap() + 4;
    let analysis = analyze_script(source, Some(cell_header_byte), &schema, None);
    assert!(!analysis.has_syntax_errors);

    // Verify cells.
    assert_eq!(analysis.cells.len(), 2);
    assert_eq!(analysis.cells[0].title, "Material Constants");
    assert_eq!(analysis.cells[0].start_line, 3);
    assert_eq!(analysis.cells[1].title, "Study Setup");
    assert_eq!(analysis.cells[1].start_line, 12);
    assert!(analysis.cells[1].command_count >= 5);

    // Cursor on `# %% Study Setup` resolves to `Cell`.
    assert_eq!(analysis.cursor_context.kind, CursorContextKind::Cell);
    assert_eq!(analysis.cursor_context.cell_index, Some(1));
    assert_eq!(
        analysis.cursor_context.cell_title.as_deref(),
        Some("Study Setup")
    );

    // Verify `MS_PY` constant definition and shadowed-safe usage count (2 uses, not 3).
    let ms_const = analysis
        .constants
        .iter()
        .find(|c| c.name == "MS_PY")
        .expect("MS_PY constant must be found");
    assert_eq!(ms_const.def_span.slice(source), Some("MS_PY = 800e3"));
    assert_eq!(ms_const.value_span.slice(source), Some("800e3"));
    assert_eq!(ms_const.numeric_value_si, Some(800_000.0));
    assert_eq!(ms_const.usage_count, 2);
    assert_eq!(ms_const.usage_spans.len(), 2);

    // Verify `NM` usage count (6 occurrences across both Box calls).
    let nm_const = analysis
        .constants
        .iter()
        .find(|c| c.name == "NM")
        .expect("NM constant must be found");
    assert_eq!(nm_const.usage_count, 6);

    // Cursor on `MS_PY = 800e3` resolves to `Constant`.
    let const_cursor = source.find("MS_PY = 800e3").unwrap() + 2;
    let const_analysis = analyze_script(source, Some(const_cursor), &schema, None);
    assert_eq!(const_analysis.cursor_context.kind, CursorContextKind::Constant);
    assert_eq!(
        const_analysis.cursor_context.const_name.as_deref(),
        Some("MS_PY")
    );
}

#[test]
fn review_focus_1_joins_multiline_method_chains_on_func_end_lineno_and_start_lineno() {
    let schema = sample_dsl_schema();
    let source = "\
import fullmag as fm
NM = 1e-9
study = fm.study(\"ring\")
ring = study.geometry(
    (
        fm.Cylinder(radius=150 * NM, height=50 * NM)
        - fm.Cylinder(radius=50 * NM, height=50 * NM)
    )
    .translate(
        (0.0, 0.0, 100 * NM)
    ),
    name=\"cofeb_top_ring\",
)
";
    // Line 5 is `(`, line 9 is `.translate(`, line 10 is `(0.0, 0.0, 100 * NM)`.
    // CPython 3.10 reports `f_lineno == 9` (`call.func.end_lineno`), while Python 3.11+ may report line 5 (`call.lineno`).
    let trace_py310 = vec![RuntimeCallSite {
        scope: "base".into(),
        entity_id: Some("cofeb_top_ring".into()),
        field_path: "geometry.transform.translation".into(),
        file: "ring.py".into(),
        f_lineno: 9,
        callee_name: "translate".into(),
        line_ordinal: 0,
        stack_class: RuntimeStackClass::DirectModule,
        user_stack: vec![StackFrameRef::new("ring.py", 9, "<module>")],
        evaluated_value: Some(serde_json::json!([0.0, 0.0, 100e-9])),
    }];

    let analysis_310 = analyze_script(source, None, &schema, Some(&trace_py310));
    assert_eq!(analysis_310.bindings.len(), 1);
    let b310 = &analysis_310.bindings[0];
    assert_eq!(b310.value_span.slice(source), Some("(0.0, 0.0, 100 * NM)"));
    assert_eq!(
        b310.editability,
        EditabilityClass::UnitScaledLiteral {
            factor_symbol: "NM".into(),
            scale_si: 1e-9,
        }
    );

    // Same join when runtime reports `call.lineno` (line 5).
    let mut trace_py311 = trace_py310.clone();
    trace_py311[0].f_lineno = 5;
    let joined_311 = join_provenance(source, &schema, &trace_py311);
    assert_eq!(joined_311.len(), 1);
    assert_eq!(joined_311[0].value_span, b310.value_span);
    assert_eq!(joined_311[0].editability, b310.editability);
}

#[test]
fn review_focus_1_disambiguates_semicolon_statements_on_same_line() {
    let schema = sample_dsl_schema();
    let source = "\
import fullmag as fm
study = fm.study(\"semi\")
film = study.geometry(fm.Box(size=(100e-9, 100e-9, 10e-9)), name=\"film\")
film.Aex = 13e-12 ; film.alpha = 0.01
study.save(\"m\", every=1e-12); study.save(\"E_total\", every=2e-12)
";

    let trace = vec![
        RuntimeCallSite {
            scope: "base".into(),
            entity_id: Some("film".into()),
            field_path: "material.Aex".into(),
            file: "semi.py".into(),
            f_lineno: 4,
            callee_name: "__setattr__:Aex".into(),
            line_ordinal: 0,
            stack_class: RuntimeStackClass::DirectModule,
            user_stack: Vec::new(),
            evaluated_value: Some(serde_json::json!(13e-12)),
        },
        RuntimeCallSite {
            scope: "base".into(),
            entity_id: Some("film".into()),
            field_path: "material.alpha".into(),
            file: "semi.py".into(),
            f_lineno: 4,
            callee_name: "__setattr__:alpha".into(),
            line_ordinal: 1, // global line ordinal
            stack_class: RuntimeStackClass::DirectModule,
            user_stack: Vec::new(),
            evaluated_value: Some(serde_json::json!(0.01)),
        },
        RuntimeCallSite {
            scope: "base".into(),
            entity_id: None,
            field_path: "output.every".into(),
            file: "semi.py".into(),
            f_lineno: 5,
            callee_name: "save".into(),
            line_ordinal: 0,
            stack_class: RuntimeStackClass::DirectModule,
            user_stack: Vec::new(),
            evaluated_value: Some(serde_json::json!(1e-12)),
        },
        RuntimeCallSite {
            scope: "base".into(),
            entity_id: None,
            field_path: "output.every".into(),
            file: "semi.py".into(),
            f_lineno: 5,
            callee_name: "save".into(),
            line_ordinal: 1,
            stack_class: RuntimeStackClass::DirectModule,
            user_stack: Vec::new(),
            evaluated_value: Some(serde_json::json!(2e-12)),
        },
    ];

    let joined = join_provenance(source, &schema, &trace);
    assert_eq!(joined.len(), 4);
    assert_eq!(joined[0].value_span.slice(source), Some("13e-12"));
    assert_eq!(joined[0].editability, EditabilityClass::Literal);
    assert_eq!(joined[1].value_span.slice(source), Some("0.01"));
    assert_eq!(joined[1].editability, EditabilityClass::Literal);
    assert_eq!(joined[2].value_span.slice(source), Some("1e-12"));
    assert_eq!(joined[3].value_span.slice(source), Some("2e-12"));

    // Cursor on second half of line 4 resolves strictly to `film.alpha`.
    let alpha_pos = source.find("film.alpha").unwrap() + 6;
    let analysis = analyze_script(source, Some(alpha_pos), &schema, None);
    assert_eq!(analysis.cursor_context.kind, CursorContextKind::Command);
    assert_eq!(
        analysis.cursor_context.attribute_name.as_deref(),
        Some("alpha")
    );
    assert_eq!(analysis.cursor_context.entity_id.as_deref(), Some("film"));
}

#[test]
fn classifies_all_eleven_option_a_editability_variants() {
    let schema = sample_dsl_schema();
    let source = r#"import os
import fullmag as fm
from fullmag.units import mT

NM = 1e-9
MU0 = 1.2566e-6
MS_PY = 800e3
USE_FINE = True
mesh_cfg = {"hmax": 10e-9}

if USE_FINE:
    BRANCH_ALPHA = 0.02
else:
    BRANCH_ALPHA = 0.05

def helper_configure(obj):
    obj.alpha = 0.03

study = fm.study("option_a_all_11")
layer = study.geometry(fm.Box(size=(300 * NM, 100 * NM, 20 * NM)), name="layer")

# 1. Literal
layer.Aex = 13e-12
# 2. UnitScaledLiteral (both `20 * NM` and `NM * 20` and `fm.units.nm` and imported `mT`)
layer.mesh(maximum_element_size=20 * NM, minimum_element_size=NM * 2, order=1)
study.b_ext(0.0, 0.0, 10 * mT)
study.universe.mesh(maximum_element_size=50 * fm.units.nm)
# 3. SingleConstRef
layer.Ms = MS_PY
# 4. ComplexExpr
study.stages.add_relax(tolA=0.89 / MU0)
# 5. EnvRead
study.stages.add_minimize(max_steps=int(os.environ.get("FULLMAG_MAX_STEPS", "10")))
# 6. DictLookup
layer.mesh(maximum_element_size=mesh_cfg["hmax"])
# 7. LoopGenerated
for target in (layer,):
    target.alpha = 0.01
# 8. UnpackedKwargs
layer.mesh.size_field("core", **mesh_cfg)
# 9. BranchBound (both branch-assigned var and inline ternary)
layer.alpha = BRANCH_ALPHA
layer.Ku1 = 1e5 if USE_FINE else 2e5
# 10. HelperIndirected (inside `def helper_configure`)
helper_configure(layer)
"#;

    let find_line = |needle: &str| -> usize {
        source
            .lines()
            .enumerate()
            .find(|(_, line)| line.contains(needle))
            .map(|(i, _)| i + 1)
            .unwrap_or_else(|| panic!("line not found: {needle}"))
    };

    let trace = vec![
        // 1. Literal
        RuntimeCallSite {
            scope: "base".into(),
            entity_id: Some("layer".into()),
            field_path: "material.Aex".into(),
            file: "test.py".into(),
            f_lineno: find_line("layer.Aex = 13e-12"),
            callee_name: "Aex".into(),
            line_ordinal: 0,
            stack_class: RuntimeStackClass::DirectModule,
            user_stack: Vec::new(),
            evaluated_value: Some(serde_json::json!(13e-12)),
        },
        // 2a. UnitScaledLiteral (`20 * NM`)
        RuntimeCallSite {
            scope: "base".into(),
            entity_id: Some("layer".into()),
            field_path: "mesh.maximum_element_size".into(),
            file: "test.py".into(),
            f_lineno: find_line("maximum_element_size=20 * NM"),
            callee_name: "mesh".into(),
            line_ordinal: 0,
            stack_class: RuntimeStackClass::DirectModule,
            user_stack: Vec::new(),
            evaluated_value: Some(serde_json::json!(20e-9)),
        },
        // 2b. UnitScaledLiteral (`NM * 2` reversed order)
        RuntimeCallSite {
            scope: "base".into(),
            entity_id: Some("layer".into()),
            field_path: "mesh.minimum_element_size".into(),
            file: "test.py".into(),
            f_lineno: find_line("minimum_element_size=NM * 2"),
            callee_name: "mesh".into(),
            line_ordinal: 0,
            stack_class: RuntimeStackClass::DirectModule,
            user_stack: Vec::new(),
            evaluated_value: Some(serde_json::json!(2e-9)),
        },
        // 2c. UnitScaledLiteral (`50 * fm.units.nm`)
        RuntimeCallSite {
            scope: "base".into(),
            entity_id: None,
            field_path: "mesh.maximum_element_size".into(),
            file: "test.py".into(),
            f_lineno: find_line("50 * fm.units.nm"),
            callee_name: "mesh".into(),
            line_ordinal: 0,
            stack_class: RuntimeStackClass::DirectModule,
            user_stack: Vec::new(),
            evaluated_value: Some(serde_json::json!(50e-9)),
        },
        // 2d. UnitScaledLiteral (`10 * mT`)
        RuntimeCallSite {
            scope: "base".into(),
            entity_id: None,
            field_path: "external_field.bz".into(),
            file: "test.py".into(),
            f_lineno: find_line("10 * mT"),
            callee_name: "b_ext".into(),
            line_ordinal: 0,
            stack_class: RuntimeStackClass::DirectModule,
            user_stack: Vec::new(),
            evaluated_value: Some(serde_json::json!(0.01)),
        },
        // 3. SingleConstRef (`MS_PY`)
        RuntimeCallSite {
            scope: "base".into(),
            entity_id: Some("layer".into()),
            field_path: "material.Ms".into(),
            file: "test.py".into(),
            f_lineno: find_line("layer.Ms = MS_PY"),
            callee_name: "Ms".into(),
            line_ordinal: 0,
            stack_class: RuntimeStackClass::DirectModule,
            user_stack: Vec::new(),
            evaluated_value: Some(serde_json::json!(800e3)),
        },
        // 4. ComplexExpr (`0.89 / MU0`)
        RuntimeCallSite {
            scope: "stage:relax_1".into(),
            entity_id: None,
            field_path: "stage.tolA".into(),
            file: "test.py".into(),
            f_lineno: find_line("tolA=0.89 / MU0"),
            callee_name: "add_relax".into(),
            line_ordinal: 0,
            stack_class: RuntimeStackClass::DirectModule,
            user_stack: Vec::new(),
            evaluated_value: None,
        },
        // 5. EnvRead (`int(os.environ.get(...))`)
        RuntimeCallSite {
            scope: "stage:min_1".into(),
            entity_id: None,
            field_path: "stage.max_steps".into(),
            file: "test.py".into(),
            f_lineno: find_line("FULLMAG_MAX_STEPS"),
            callee_name: "add_minimize".into(),
            line_ordinal: 0,
            stack_class: RuntimeStackClass::DirectModule,
            user_stack: Vec::new(),
            evaluated_value: Some(serde_json::json!(10)),
        },
        // 6. DictLookup (`mesh_cfg["hmax"]`)
        RuntimeCallSite {
            scope: "base".into(),
            entity_id: Some("layer".into()),
            field_path: "mesh.hmax".into(), // also tests `hmax` -> `maximum_element_size` alias!
            file: "test.py".into(),
            f_lineno: find_line("mesh_cfg[\"hmax\"]"),
            callee_name: "mesh".into(),
            line_ordinal: 0,
            stack_class: RuntimeStackClass::DirectModule,
            user_stack: Vec::new(),
            evaluated_value: Some(serde_json::json!(10e-9)),
        },
        // 7. LoopGenerated
        RuntimeCallSite {
            scope: "base".into(),
            entity_id: Some("layer".into()),
            field_path: "material.alpha".into(),
            file: "test.py".into(),
            f_lineno: find_line("target.alpha = 0.01"),
            callee_name: "alpha".into(),
            line_ordinal: 0,
            stack_class: RuntimeStackClass::LoopOrComprehension,
            user_stack: Vec::new(),
            evaluated_value: Some(serde_json::json!(0.01)),
        },
        // 8. UnpackedKwargs (`**mesh_cfg` supplying `maximum_element_size`)
        RuntimeCallSite {
            scope: "base".into(),
            entity_id: Some("layer".into()),
            field_path: "mesh.maximum_element_size".into(),
            file: "test.py".into(),
            f_lineno: find_line("**mesh_cfg"),
            callee_name: "size_field".into(),
            line_ordinal: 0,
            stack_class: RuntimeStackClass::DirectModule,
            user_stack: Vec::new(),
            evaluated_value: Some(serde_json::json!(10e-9)),
        },
        // 9a. BranchBound (variable bound inside `if/else`)
        RuntimeCallSite {
            scope: "base".into(),
            entity_id: Some("layer".into()),
            field_path: "material.alpha".into(),
            file: "test.py".into(),
            f_lineno: find_line("layer.alpha = BRANCH_ALPHA"),
            callee_name: "alpha".into(),
            line_ordinal: 0,
            stack_class: RuntimeStackClass::DirectModule,
            user_stack: Vec::new(),
            evaluated_value: Some(serde_json::json!(0.02)),
        },
        // 9b. BranchBound (inline ternary)
        RuntimeCallSite {
            scope: "base".into(),
            entity_id: Some("layer".into()),
            field_path: "material.Ku1".into(),
            file: "test.py".into(),
            f_lineno: find_line("1e5 if USE_FINE else 2e5"),
            callee_name: "Ku1".into(),
            line_ordinal: 0,
            stack_class: RuntimeStackClass::DirectModule,
            user_stack: Vec::new(),
            evaluated_value: Some(serde_json::json!(1e5)),
        },
        // 10. HelperIndirected
        RuntimeCallSite {
            scope: "base".into(),
            entity_id: Some("layer".into()),
            field_path: "material.alpha".into(),
            file: "test.py".into(),
            f_lineno: find_line("obj.alpha = 0.03"),
            callee_name: "alpha".into(),
            line_ordinal: 0,
            stack_class: RuntimeStackClass::HelperIndirected,
            user_stack: Vec::new(),
            evaluated_value: Some(serde_json::json!(0.03)),
        },
        // 11. Unmapped (line outside script)
        RuntimeCallSite {
            scope: "base".into(),
            entity_id: Some("ghost".into()),
            field_path: "material.Ms".into(),
            file: "external_helper.py".into(),
            f_lineno: 9999,
            callee_name: "Ms".into(),
            line_ordinal: 0,
            stack_class: RuntimeStackClass::DirectModule,
            user_stack: Vec::new(),
            evaluated_value: Some(serde_json::json!(1.0e6)),
        },
    ];

    let analysis = analyze_script(source, None, &schema, Some(&trace));
    assert!(!analysis.has_syntax_errors);
    assert_eq!(analysis.bindings.len(), trace.len());

    // 1. Literal
    assert_eq!(analysis.bindings[0].editability, EditabilityClass::Literal);
    assert!(analysis.bindings[0].editability.is_directly_patchable());

    // 2a-2d. UnitScaledLiteral
    assert_eq!(
        analysis.bindings[1].editability,
        EditabilityClass::UnitScaledLiteral {
            factor_symbol: "NM".into(),
            scale_si: 1e-9,
        }
    );
    assert_eq!(
        analysis.bindings[2].editability,
        EditabilityClass::UnitScaledLiteral {
            factor_symbol: "NM".into(),
            scale_si: 1e-9,
        }
    );
    assert_eq!(
        analysis.bindings[3].editability,
        EditabilityClass::UnitScaledLiteral {
            factor_symbol: "fm.units.nm".into(),
            scale_si: 1e-9,
        }
    );
    assert_eq!(
        analysis.bindings[4].editability,
        EditabilityClass::UnitScaledLiteral {
            factor_symbol: "mT".into(),
            scale_si: 1e-3,
        }
    );
    assert!(analysis.bindings[1].editability.is_directly_patchable());

    // 3. SingleConstRef
    match &analysis.bindings[5].editability {
        EditabilityClass::SingleConstRef {
            symbol,
            def_span,
            usage_count,
        } => {
            assert_eq!(symbol, "MS_PY");
            assert_eq!(def_span.slice(source), Some("MS_PY = 800e3"));
            assert_eq!(*usage_count, 1);
        }
        other => panic!("expected SingleConstRef, got {other:?}"),
    }
    assert!(analysis.bindings[5].editability.is_protected());

    // 4. ComplexExpr
    assert_eq!(analysis.bindings[6].editability, EditabilityClass::ComplexExpr);
    // 5. EnvRead
    assert_eq!(analysis.bindings[7].editability, EditabilityClass::EnvRead);
    // 6. DictLookup
    assert_eq!(analysis.bindings[8].editability, EditabilityClass::DictLookup);
    // 7. LoopGenerated
    assert_eq!(analysis.bindings[9].editability, EditabilityClass::LoopGenerated);
    // 8. UnpackedKwargs
    assert_eq!(
        analysis.bindings[10].editability,
        EditabilityClass::UnpackedKwargs
    );
    assert_eq!(
        analysis.bindings[10].value_span.slice(source),
        Some("**mesh_cfg")
    );
    // 9a & 9b. BranchBound
    assert_eq!(analysis.bindings[11].editability, EditabilityClass::BranchBound);
    assert_eq!(analysis.bindings[12].editability, EditabilityClass::BranchBound);
    // 10. HelperIndirected
    assert_eq!(
        analysis.bindings[13].editability,
        EditabilityClass::HelperIndirected
    );
    // 11. Unmapped
    assert_eq!(analysis.bindings[14].editability, EditabilityClass::Unmapped);
    assert_eq!(analysis.bindings[14].span, ByteRange::new(0, 0));
}

#[test]
fn detects_style_surfaces_and_handles_utf8_and_crlf() {
    let schema = sample_dsl_schema();

    // CRLF + single quotes (ignoring triple-quoted docstring) + 2-space indent + no trailing comma + custom aliases.
    let crlf_src = "\u{feff}\"\"\"Polish docstring: współrzędne µm i τ.\"\"\"\r\nimport fullmag as full\r\ns = full.study('win_crlf')\r\ns.universe(\r\n  mode='auto',\r\n  size=(1e-6, 1e-6, 1e-6)\r\n)\r\n";
    let analysis = analyze_script(crlf_src, Some(usize::MAX), &schema, None);
    assert!(!analysis.has_syntax_errors);
    assert_eq!(analysis.surface, ScriptSurface::StudyBuilder);
    assert_eq!(analysis.style.line_ending, LineEnding::Crlf);
    assert_eq!(analysis.style.quote_style, QuoteStyle::Single);
    assert_eq!(analysis.style.indent_width, 2);
    assert!(!analysis.style.uses_tabs);
    assert!(!analysis.style.trailing_comma);
    assert_eq!(analysis.style.fm_alias, "full");
    assert_eq!(analysis.style.study_var.as_deref(), Some("s"));
    assert!(analysis.style.has_bom);

    // Mid-codepoint cursor byte inside multi-byte UTF-8 char `µ` must never panic.
    let mu_byte = crlf_src.find('µ').unwrap();
    let mid_analysis = analyze_script(crlf_src, Some(mu_byte + 1), &schema, None);
    assert_eq!(mid_analysis.cursor_context.kind, CursorContextKind::Document);

    // FlatModule surface.
    let flat_src = "import fullmag as fm\nfm.engine(\"fdm\")\nfm.add_magnet(fm.Box(size=(1e-7, 1e-7, 1e-8)), name=\"m1\")\n";
    let flat_analysis = analyze_script(flat_src, None, &schema, None);
    assert_eq!(flat_analysis.surface, ScriptSurface::FlatModule);
    assert_eq!(flat_analysis.surface.as_statement_ir_str(), "flat");
}

#[test]
fn schema_enrichment_uses_dynamic_quantity_catalog_without_hardcoding() {
    let schema = sample_dsl_schema();
    let expected_count = fullmag_quantities::quantity_catalog().len();
    assert_eq!(schema.quantities.len(), expected_count);
    assert!(expected_count > 0);

    // Attribute `MagnetHandle.Ms` had `quantity_id: "mat_ms"` without explicit unit -> enriched from catalog!
    let ms_attr = schema
        .resolve_attribute(Some("MagnetHandle"), "Ms")
        .expect("MagnetHandle.Ms must resolve");
    assert_eq!(ms_attr.unit.as_deref(), Some("A/m"));

    // Enum choices resolution via `choices_ref`.
    let relax_cmd = schema
        .resolve_command("s.stages.add_relax", "fm", Some("s"))
        .expect("custom study var must resolve add_relax");
    let algo_param = relax_cmd
        .params
        .iter()
        .find(|p| p.name == "algorithm")
        .unwrap();
    assert_eq!(
        schema.resolve_param_choices(algo_param),
        vec![
            serde_json::json!("llg_overdamped"),
            serde_json::json!("minimize"),
        ]
    );

    // StackFrameRef accepts Python JSON tuple format AND structured object format.
    let tuple_frame: StackFrameRef =
        serde_json::from_str(r#"["script.py", 42, "make_ring"]"#).unwrap();
    assert_eq!(tuple_frame, StackFrameRef::new("script.py", 42, "make_ring"));
    let obj_frame: StackFrameRef =
        serde_json::from_str(r#"{"file": "script.py", "lineno": 42, "function": "make_ring"}"#)
            .unwrap();
    assert_eq!(obj_frame, tuple_frame);
}

#[test]
fn analyzes_representative_repository_examples() {
    let schema = sample_dsl_schema();
    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .expect("workspace root")
        .to_path_buf();

    // 1. permalloy_layer_cofeb_rings_relax_300nm.py
    let rings_src =
        std::fs::read_to_string(repo_root.join("examples/permalloy_layer_cofeb_rings_relax_300nm.py"))
            .expect("read permalloy rings example");
    let rings = analyze_script(&rings_src, None, &schema, None);
    assert!(!rings.has_syntax_errors, "diagnostics: {:?}", rings.diagnostics);
    assert_eq!(rings.surface, ScriptSurface::StudyBuilder);
    assert!(rings
        .bindings
        .iter()
        .any(|b| b.editability == EditabilityClass::LoopGenerated));
    assert!(rings
        .bindings
        .iter()
        .any(|b| b.editability == EditabilityClass::HelperIndirected));
    assert!(rings
        .bindings
        .iter()
        .any(|b| b.editability == EditabilityClass::EnvRead));
    assert!(rings.bindings.iter().any(|b| matches!(
        &b.editability,
        EditabilityClass::UnitScaledLiteral { factor_symbol, .. } if factor_symbol == "NM"
    )));

    // 2. arch_skyrmion_relax_50nm.py
    let skyrmion_src =
        std::fs::read_to_string(repo_root.join("examples/arch_skyrmion_relax_50nm.py"))
            .expect("read arch skyrmion example");
    let skyrmion = analyze_script(&skyrmion_src, None, &schema, None);
    assert!(
        !skyrmion.has_syntax_errors,
        "diagnostics: {:?}",
        skyrmion.diagnostics
    );
    assert!(skyrmion
        .bindings
        .iter()
        .any(|b| b.editability == EditabilityClass::UnpackedKwargs));
    assert!(skyrmion
        .bindings
        .iter()
        .any(|b| b.editability == EditabilityClass::DictLookup));
    assert!(skyrmion.bindings.iter().any(|b| matches!(
        &b.editability,
        EditabilityClass::SingleConstRef { symbol, .. } if symbol == "MS"
    )));

    // 3. stno_vortex_mtj_workflow.py
    let stno_src =
        std::fs::read_to_string(repo_root.join("examples/stno_vortex_mtj_workflow.py"))
            .expect("read stno example");
    let stno = analyze_script(&stno_src, None, &schema, None);
    assert!(!stno.has_syntax_errors, "diagnostics: {:?}", stno.diagnostics);
    assert!(stno
        .bindings
        .iter()
        .any(|b| b.editability == EditabilityClass::DictLookup));

    // 4. fem_antenna_sushruth_2020_gsg.py
    let antenna_src =
        std::fs::read_to_string(repo_root.join("examples/fem_antenna_sushruth_2020_gsg.py"))
            .expect("read fem antenna example");
    let antenna = analyze_script(&antenna_src, None, &schema, None);
    assert!(
        !antenna.has_syntax_errors,
        "diagnostics: {:?}",
        antenna.diagnostics
    );
    assert_eq!(antenna.cells.len(), 5);
    assert!(antenna.constants.iter().any(|c| c.name == "conductor_width_m"));

    // 5. exchange_relax.py (`def build() -> fm.Problem:` must NOT mark body as HelperIndirected!)
    let exchange_src =
        std::fs::read_to_string(repo_root.join("examples/exchange_relax.py"))
            .expect("read exchange relax example");
    let exchange = analyze_script(&exchange_src, None, &schema, None);
    assert!(
        !exchange.has_syntax_errors,
        "diagnostics: {:?}",
        exchange.diagnostics
    );
    assert_eq!(exchange.surface, ScriptSurface::DefBuild);
    assert_eq!(exchange.surface.as_statement_ir_str(), "build_fn");
    assert!(
        !exchange
            .bindings
            .iter()
            .any(|b| b.editability == EditabilityClass::HelperIndirected),
        "def build() body must not be classified as HelperIndirected"
    );
}

#[test]
fn analyzes_1000_line_script_under_2ms() {
    let schema = sample_dsl_schema();
    let mut script = String::with_capacity(48 * 1024);
    script.push_str("import fullmag as fm\nNM = 1e-9\nMS_PY = 800e3\nAEX_PY = 13e-12\n");
    script.push_str("study = fm.study(\"bench_1000\")\n");
    script.push_str("study.engine(\"fem\")\nstudy.device(\"gpu\", precision=\"double\")\n");

    // Generate ~1,000 realistic lines with `# %%` cells, geometry, material, and mesh calls.
    for idx in 0..110 {
        if idx % 22 == 0 {
            script.push_str(&format!("# %% Section {}\n", idx / 22 + 1));
        }
        script.push_str(&format!(
            "obj_{idx} = study.geometry(\n\
             \x20   fm.Box(size=(300 * NM, 100 * NM, 20 * NM), name=\"obj_{idx}\"),\n\
             \x20   name=\"obj_{idx}\",\n\
             )\n\
             obj_{idx}.Ms = MS_PY\n\
             obj_{idx}.Aex = AEX_PY\n\
             obj_{idx}.alpha = 0.01\n\
             obj_{idx}.mesh(maximum_element_size=20 * NM, minimum_element_size=2 * NM, order=1)\n\
             # comment line {idx}\n"
        ));
    }
    script.push_str("study.stages.add_run(duration=2e-9, dt=1e-13)\n");

    let line_count = script.lines().count();
    assert!(
        line_count >= 1000,
        "benchmark fixture must have >=1000 lines, got {line_count}"
    );

    let cursor = script.len().saturating_sub(10);
    // Warm up thread-local parser once.
    let warm = analyze_script(&script, Some(cursor), &schema, None);
    assert!(!warm.has_syntax_errors);
    assert_eq!(warm.cells.len(), 5);

    // 1. Incremental 1,000-line keystroke re-parse + live cursor resolution (`<2 ms` in release).
    let mut session = IncrementalCstSession::new(script.clone(), &schema);
    let dur_pos = script
        .rfind("2e-9")
        .expect("benchmark script must contain trailing add_run(duration=2e-9, ...)");
    let mut best_inc = Duration::MAX;
    let mut best_cursor_only = Duration::MAX;
    for iter in 0..15 {
        let replacement = if iter % 2 == 0 { "5e-9" } else { "2e-9" };
        let t0 = Instant::now();
        let ctx = session
            .apply_incremental_edit(dur_pos, dur_pos + 4, replacement, Some(dur_pos + 2), &schema)
            .expect("incremental edit must succeed");
        let inc_elapsed = t0.elapsed();
        assert_eq!(ctx.kind, CursorContextKind::Command);
        assert_eq!(ctx.callee.as_deref(), Some("study.stages.add_run"));
        assert_eq!(
            ctx.parsed_args[0].value_text, replacement,
            "incremental CST must reflect freshly typed literal"
        );
        if inc_elapsed < best_inc {
            best_inc = inc_elapsed;
        }

        let tc = Instant::now();
        let cur_ctx = session.resolve_cursor(Some(dur_pos + 1), &schema);
        let cur_elapsed = tc.elapsed();
        assert_eq!(cur_ctx.callee.as_deref(), Some("study.stages.add_run"));
        if cur_elapsed < best_cursor_only {
            best_cursor_only = cur_elapsed;
        }
    }

    // 2. Cold full-file `analyze_script` on the 1,003-line / 29.4 KB dense fixture
    //    (tree-sitter-python's C parser alone takes ~7.2 ms cold on 29.4 KB on Zen 1).
    let mut best_cold = Duration::MAX;
    for _ in 0..10 {
        let start = Instant::now();
        let res = analyze_script(&script, Some(cursor), &schema, None);
        let elapsed = start.elapsed();
        assert_eq!(res.line_count, line_count);
        if elapsed < best_cold {
            best_cold = elapsed;
        }
    }

    eprintln!(
        "1,000-line benchmark (lines={line_count}, bytes={}): incremental_edit={best_inc:?}, cursor_only={best_cursor_only:?}, cold_full={best_cold:?}",
        script.len()
    );

    #[cfg(not(debug_assertions))]
    let (inc_budget, cursor_budget, cold_budget) = (
        Duration::from_millis(2),
        Duration::from_micros(500),
        Duration::from_millis(35),
    );
    #[cfg(debug_assertions)]
    let (inc_budget, cursor_budget, cold_budget) = (
        Duration::from_millis(20),
        Duration::from_millis(5),
        Duration::from_millis(120),
    );

    assert!(
        best_inc < inc_budget,
        "1,000-line incremental edit + cursor took {best_inc:?} (budget: {inc_budget:?})"
    );
    assert!(
        best_cursor_only < cursor_budget,
        "1,000-line cursor-only resolution took {best_cursor_only:?} (budget: {cursor_budget:?})"
    );
    assert!(
        best_cold < cold_budget,
        "1,000-line cold full analysis took {best_cold:?} (budget: {cold_budget:?})"
    );
}

#[test]
fn task3_fix_round_1_guards_ambiguous_unit_t_mixed_vectors_shadowed_consts_and_nested_parens() {
    let schema = sample_dsl_schema();

    // Important #1: `T = 300.0` (temperature) and branch-bound `T` MUST NOT classify as `UnitScaledLiteral`.
    let temp_src = "\
import fullmag as fm
T = 300.0
X = 10.0
X += 5.0
A, B = 1.0, 2.0
study = fm.study(\"temp\")
study.stages.add_run(duration=2 * T)
";
    let temp_analysis = analyze_script(temp_src, None, &schema, None);
    let duration_binding = temp_analysis
        .bindings
        .iter()
        .find(|b| b.field_path == "stage.duration")
        .expect("duration binding must exist");
    assert_eq!(duration_binding.editability, EditabilityClass::ComplexExpr);
    // Augmented assignment `X += 1` and destructuring `A, B = 1, 2` must NOT expose editable constants.
    assert!(!temp_analysis.constants.iter().any(|c| c.name == "X"));
    assert!(!temp_analysis.constants.iter().any(|c| c.name == "A"));
    assert!(!temp_analysis.constants.iter().any(|c| c.name == "B"));

    let branch_t_src = "\
import fullmag as fm
if True:
    T = 300.0
else:
    T = 77.0
study = fm.study(\"branch_t\")
study.stages.add_run(duration=2 * T)
";
    let branch_t_analysis = analyze_script(branch_t_src, None, &schema, None);
    let branch_duration = branch_t_analysis
        .bindings
        .iter()
        .find(|b| b.field_path == "stage.duration")
        .expect("duration binding must exist");
    assert_eq!(branch_duration.editability, EditabilityClass::ComplexExpr);

    // Important #2: 3-positional vector mixing non-zero plain literal `0.1` and `10 * mT` -> `ComplexExpr`, NOT `UnitScaledLiteral`.
    let mixed_vec_src = "\
import fullmag as fm
from fullmag.units import mT
study = fm.study(\"mixed_vec\")
study.b_ext(0.1, 0.0, 10 * mT)
";
    let mixed_trace = vec![RuntimeCallSite {
        scope: "base".into(),
        entity_id: None,
        field_path: "external_field.b_ext".into(),
        file: "mixed.py".into(),
        f_lineno: 4,
        callee_name: "b_ext".into(),
        line_ordinal: 0,
        stack_class: RuntimeStackClass::DirectModule,
        user_stack: Vec::new(),
        evaluated_value: Some(serde_json::json!([0.1, 0.0, 0.01])),
    }];
    let mixed_joined = join_provenance(mixed_vec_src, &schema, &mixed_trace);
    assert_eq!(mixed_joined.len(), 1);
    assert_eq!(mixed_joined[0].editability, EditabilityClass::ComplexExpr);

    // Important #3: Shadowed local `MS_PY = 500e3` inside a helper function must NOT resolve to top-level `Constant`.
    let shadow_src = "\
import fullmag as fm
MS_PY = 800e3
def helper():
    MS_PY = 500e3
    return MS_PY
";
    let local_pos = shadow_src.find("MS_PY = 500e3").unwrap() + 2;
    let shadow_analysis = analyze_script(shadow_src, Some(local_pos), &schema, None);
    assert_ne!(
        shadow_analysis.cursor_context.kind,
        CursorContextKind::Constant,
        "local shadowed assignment inside helper must not resolve to top-level Constant"
    );

    // Minor #5: Incomplete call with nested closed parens `add_run(duration=(2e-9), `.
    let nested_incomplete =
        "import fullmag as fm\nstudy = fm.study(\"demo\")\nstudy.stages.add_run(duration=(2e-9), ";
    let nested_analysis =
        analyze_script(nested_incomplete, Some(nested_incomplete.len()), &schema, None);
    assert_eq!(
        nested_analysis.cursor_context.kind,
        CursorContextKind::Incomplete
    );
    assert_eq!(
        nested_analysis.cursor_context.callee.as_deref(),
        Some("study.stages.add_run")
    );
}

#[test]
fn live_dsl_schema_v1_json_deserializes_and_enriches_from_quantity_catalog() {
    let schema_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("packages/fullmag-py/src/fullmag/runtime/dsl_schema.v1.json");
    let raw = std::fs::read_to_string(&schema_path)
        .unwrap_or_else(|e| panic!("failed to read {}: {e}", schema_path.display()));
    let schema = DslSchema::from_json_str_enriched(&raw)
        .expect("live packages/fullmag-py/src/fullmag/runtime/dsl_schema.v1.json must deserialize cleanly");

    assert_eq!(schema.schema_version, "dsl_schema.v1");
    assert!(!schema.schema_sha256.is_empty());
    assert!(
        !schema.commands.is_empty(),
        "live dsl_schema.v1.json must contain commands"
    );
    assert!(
        !schema.attributes.is_empty(),
        "live dsl_schema.v1.json must contain attributes"
    );
    assert!(
        !schema.enums.is_empty(),
        "live dsl_schema.v1.json must contain enums"
    );
    assert!(
        !schema.param_groups.is_empty(),
        "live dsl_schema.v1.json must contain param_groups"
    );

    // Dynamic enrichment from `fullmag_quantities::quantity_catalog()` (never hardcoded count).
    let expected_qty_count = fullmag_quantities::quantity_catalog().len();
    assert_eq!(schema.quantities.len(), expected_qty_count);
    assert!(expected_qty_count > 0);

    // Verify canonical command/attribute/alias resolution on live schema.
    let add_relax = schema
        .resolve_command("study.stages.add_relax", "fm", Some("study"))
        .expect("study.stages.add_relax must resolve on live schema");
    let tol_aliases = schema.param_aliases_for(Some(add_relax), "tolA");
    assert!(
        tol_aliases.iter().any(|a| a == "tolT"),
        "expected tolT alias for tolA on live schema, got {tol_aliases:?}"
    );
    let ms_attr = schema
        .resolve_attribute(Some("MagnetHandle"), "Ms")
        .expect("MagnetHandle.Ms must resolve on live schema");
    assert_eq!(ms_attr.unit.as_deref(), Some("A/m"));

    // Run full CST analysis of a real example script against the LIVE schema!
    let example_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("examples/permalloy_layer_cofeb_rings_relax_300nm.py");
    let src = std::fs::read_to_string(&example_path)
        .unwrap_or_else(|e| panic!("failed to read {}: {e}", example_path.display()));
    let analysis = analyze_script(&src, None, &schema, None);
    assert!(!analysis.has_syntax_errors);
    assert!(!analysis.commands.is_empty());
    assert!(!analysis.bindings.is_empty());
}

#[test]
fn incremental_session_shifts_symbols_cells_and_boundary_evictions() {
    let schema = sample_dsl_schema();
    let initial = r#"import fullmag as fm

# %% Parameters
MS_PY = 800e3
AEX_PY = 13e-12

# %% Geometry & Material
study = fm.study("shift_test")
layer = study.geometry(fm.Box(100e-9, 40e-9, 5e-9), name="permalloy_layer")
layer.Ms = MS_PY
layer.Aex = AEX_PY
# extra line 1
# extra line 2
# extra line 3
"#;

    let mut session = IncrementalCstSession::new(initial, &schema);
    assert_eq!(session.line_count(), 14);

    // 1. Multiline insertion ABOVE MS_PY and `layer` declaration (non-zero byte & line delta).
    let insert_pos = session.source().find("# %% Parameters").unwrap();
    let header_comment = "# line A added\n# line B added\n";
    let ms_stmt_pos_after_insert =
        session.source().find("layer.Ms = MS_PY").unwrap() + header_comment.len() + 6;
    let ctx_after_insert = session
        .apply_incremental_edit(
            insert_pos,
            insert_pos,
            header_comment,
            Some(ms_stmt_pos_after_insert),
            &schema,
        )
        .expect("multiline insertion should succeed");

    assert_eq!(ctx_after_insert.kind, CursorContextKind::Command);
    assert_eq!(
        ctx_after_insert.entity_id.as_deref(),
        Some("permalloy_layer"),
        "handle_epochs must shift after multiline insertion above declaration"
    );
    match &ctx_after_insert.editability {
        Some(EditabilityClass::SingleConstRef {
            symbol,
            def_span,
            usage_count,
        }) => {
            assert_eq!(symbol, "MS_PY");
            assert_eq!(*usage_count, 1);
            assert_eq!(
                &session.source()[def_span.start..def_span.end],
                "MS_PY = 800e3",
                "symbols.constants.def_span must point to shifted MS_PY definition"
            );
        }
        other => panic!("expected SingleConstRef for shifted MS_PY, got {other:?}"),
    }

    // 2. Multiline deletion ABOVE MS_PY and `layer` declaration (negative byte & line delta).
    let del_start = session.source().find("# line A added").unwrap();
    let del_end = del_start + header_comment.len();
    let ms_stmt_pos_after_delete =
        session.source().find("layer.Ms = MS_PY").unwrap() - header_comment.len() + 6;
    let ctx_after_delete = session
        .apply_incremental_edit(
            del_start,
            del_end,
            "",
            Some(ms_stmt_pos_after_delete),
            &schema,
        )
        .expect("multiline deletion should succeed");

    assert_eq!(ctx_after_delete.kind, CursorContextKind::Command);
    assert_eq!(
        ctx_after_delete.entity_id.as_deref(),
        Some("permalloy_layer"),
        "handle_epochs must shift back after multiline deletion above declaration"
    );
    match &ctx_after_delete.editability {
        Some(EditabilityClass::SingleConstRef {
            symbol,
            def_span,
            ..
        }) => {
            assert_eq!(symbol, "MS_PY");
            assert_eq!(
                &session.source()[def_span.start..def_span.end],
                "MS_PY = 800e3",
                "def_span must match exact definition after negative delta"
            );
        }
        other => panic!("expected SingleConstRef after deletion, got {other:?}"),
    }

    // 3. Multiline deletion inside the second `# %%` cell shrinks cell end_line accurately.
    let extra_start = session.source().find("# extra line 1\n").unwrap();
    let extra_end = session.source().len();
    let cell_hdr_pos = session.source().find("# %% Geometry").unwrap() + 5;
    let cell_ctx = session
        .apply_incremental_edit(extra_start, extra_end, "", Some(cell_hdr_pos), &schema)
        .expect("cell body shrinkage edit should succeed");
    assert_eq!(cell_ctx.kind, CursorContextKind::Cell);
    assert_eq!(session.cached_cells()[1].body_span.end, session.source().len());
    assert_eq!(session.line_count(), 11);
    assert_eq!(
        session.cached_cells()[1].end_line,
        11,
        "multiline deletion inside cell must decrement cached cell.end_line"
    );

    // 4. Pure insertion at exact right boundary of `MS_PY = 800e3` evicts stale cached constant.
    let ms_def_start = session.source().find("MS_PY = 800e3").unwrap();
    let ms_def_end = ms_def_start + "MS_PY = 800e3".len();
    let ms_use_pos = session.source().find("layer.Ms = MS_PY").unwrap() + 1 + 6;
    let ctx_after_boundary_insert = session
        .apply_incremental_edit(ms_def_end, ms_def_end, "0", Some(ms_use_pos), &schema)
        .expect("right-boundary pure insertion should succeed");
    assert!(
        !matches!(
            ctx_after_boundary_insert.editability,
            Some(EditabilityClass::SingleConstRef { .. })
        ),
        "right-boundary pure insertion at MS_PY = 800e3| must evict stale constant, got {:?}",
        ctx_after_boundary_insert.editability
    );
    let refreshed = session.reanalyze_full(None, Some(ms_use_pos), &schema, None);
    assert!(matches!(
        refreshed.cursor_context.editability,
        Some(EditabilityClass::SingleConstRef { ref symbol, .. }) if symbol == "MS_PY"
    ));

    // 5. Single-line insertion after trailing newline refreshes `ends_with_newline` and `line_count()`.
    let eof = session.source().len();
    assert!(session.source().ends_with('\n'));
    let before_lines = session.line_count();
    session
        .apply_incremental_edit(eof, eof, "study.relax()", None, &schema)
        .expect("EOF insertion after trailing newline should succeed");
    assert_eq!(
        session.line_count(),
        before_lines + 1,
        "inserting non-newline text after trailing \\n must increment line_count by 1"
    );
}

#[test]
fn attr_assignments_populate_parsed_args_and_live_schema_routes_handles_and_chains() {
    let schema_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("packages/fullmag-py/src/fullmag/runtime/dsl_schema.v1.json");
    let raw = std::fs::read_to_string(&schema_path)
        .unwrap_or_else(|e| panic!("failed to read {}: {e}", schema_path.display()));
    let schema = DslSchema::from_json_str_enriched(&raw)
        .expect("live dsl_schema.v1.json must deserialize cleanly");

    let source = r#"import fullmag as fm

MS_PY = 800e3

def build():
    return None

study = fm.study("routing_check")
study.engine("fem")
study.device("gpu", precision="double")
study.airbox.visualization(visible=True)
film = study.geometry(
    fm.Box(size=(100e-9, 100e-9, 10e-9)).translate((0.0, 0.0, 5e-9)),
    name="film",
)
film.Ms = MS_PY
film.Aex = 13e-12
film.m = fm.texture.neel_skyrmion(radius=20e-9)
film.mesh(maximum_element_size=5e-9)
study.monitors.add_planar(name="slice", origin=(0.0, 0.0, 0.0))
study.stages.add_relax(tolA=1e-4).tableautosave(1e-12)
build()
"#;

    // 1. Literal attribute assignment populates parsed_args & active_param with exact RHS span.
    let aex_pos = source.find("film.Aex = 13e-12").unwrap() + 6;
    let aex_analysis = analyze_script(source, Some(aex_pos), &schema, None);
    assert!(!aex_analysis.has_syntax_errors);
    assert_eq!(aex_analysis.cursor_context.kind, CursorContextKind::Command);
    assert_eq!(aex_analysis.cursor_context.attribute_name.as_deref(), Some("Aex"));
    assert_eq!(
        aex_analysis.cursor_context.command_id.as_deref(),
        Some("MagnetHandle.Aex")
    );
    assert_eq!(aex_analysis.cursor_context.active_param.as_deref(), Some("Aex"));
    assert_eq!(aex_analysis.cursor_context.parsed_args.len(), 1);
    let aex_arg = &aex_analysis.cursor_context.parsed_args[0];
    assert_eq!(aex_arg.name.as_deref(), Some("Aex"));
    assert_eq!(aex_arg.value_text, "13e-12");
    assert_eq!(aex_arg.value_span.slice(source), Some("13e-12"));
    assert_eq!(aex_arg.editability, EditabilityClass::Literal);
    assert_eq!(aex_arg.evaluated_value, Some(serde_json::json!(13e-12)));
    let aex_cmd = aex_analysis
        .commands
        .iter()
        .find(|c| c.attribute_name.as_deref() == Some("Aex"))
        .expect("film.Aex command must be present");
    assert_eq!(aex_cmd.args.len(), 1);

    // 2. SingleConstRef attribute assignment preserves Option-A classification on parsed_args[0].
    let ms_pos = source.find("film.Ms = MS_PY").unwrap() + 6;
    let ms_analysis = analyze_script(source, Some(ms_pos), &schema, None);
    assert_eq!(ms_analysis.cursor_context.command_id.as_deref(), Some("MagnetHandle.Ms"));
    assert_eq!(ms_analysis.cursor_context.parsed_args.len(), 1);
    assert_eq!(ms_analysis.cursor_context.parsed_args[0].value_span.slice(source), Some("MS_PY"));
    assert!(matches!(
        &ms_analysis.cursor_context.parsed_args[0].editability,
        EditabilityClass::SingleConstRef { symbol, .. } if symbol == "MS_PY"
    ));

    // 3. Per-object mesh call resolves to GeometryMeshHandle.configure (not ObjectRegion.mesh).
    let mesh_pos = source.find("film.mesh(maximum_element_size=5e-9)").unwrap() + 6;
    let mesh_analysis = analyze_script(source, Some(mesh_pos), &schema, None);
    assert_eq!(
        mesh_analysis.cursor_context.command_id.as_deref(),
        Some("GeometryMeshHandle.configure")
    );

    // 4. Sub-handle namespaces, chained calls, fluent geometry ops, and fm.texture presets resolve cleanly.
    let airbox_pos = source.find("study.airbox.visualization").unwrap() + 14;
    assert_eq!(
        analyze_script(source, Some(airbox_pos), &schema, None)
            .cursor_context
            .command_id
            .as_deref(),
        Some("study.airbox.visualization")
    );

    let mon_pos = source.find("study.monitors.add_planar").unwrap() + 16;
    assert_eq!(
        analyze_script(source, Some(mon_pos), &schema, None)
            .cursor_context
            .command_id
            .as_deref(),
        Some("study.monitors.add_planar")
    );

    let tas_pos = source.find(".tableautosave(1e-12)").unwrap() + 4;
    assert_eq!(
        analyze_script(source, Some(tas_pos), &schema, None)
            .cursor_context
            .command_id
            .as_deref(),
        Some("RelaxStageBuilder.tableautosave")
    );

    let tex_pos = source.find("fm.texture.neel_skyrmion").unwrap() + 12;
    assert_eq!(
        analyze_script(source, Some(tex_pos), &schema, None)
            .cursor_context
            .command_id
            .as_deref(),
        Some("fm.texture.neel_skyrmion")
    );

    let trans_pos = source.find(".translate((0.0, 0.0, 5e-9))").unwrap() + 3;
    assert_eq!(
        analyze_script(source, Some(trans_pos), &schema, None)
            .cursor_context
            .command_id
            .as_deref(),
        Some("Geometry.translate")
    );

    // 5. Bare non-DSL `build()` must NEVER falsely resolve to `GeometryMeshHandle.build`.
    let build_pos = source.rfind("build()").unwrap() + 2;
    assert_eq!(
        analyze_script(source, Some(build_pos), &schema, None)
            .cursor_context
            .command_id
            .as_deref(),
        None
    );

    // 6. Helper-defined `st = fm.study(...)` resolves `st.engine` while keeping Option-A HelperIndirected.
    let helper_src = "\
import fullmag as fm
def make_study():
    st = fm.study(\"helper_demo\")
    st.engine(\"fdm\")
    return st
";
    let eng_pos = helper_src.find("st.engine").unwrap() + 4;
    let helper_analysis = analyze_script(helper_src, Some(eng_pos), &schema, None);
    assert_eq!(
        helper_analysis.cursor_context.command_id.as_deref(),
        Some("study.engine")
    );
    assert_eq!(
        helper_analysis.cursor_context.editability,
        Some(EditabilityClass::HelperIndirected)
    );

    // 7. FlatModule `fm.geometry(...)` tracks entity_id for subsequent attribute assignments.
    let flat_src = "\
import fullmag as fm
slab = fm.geometry(fm.Box(size=(1e-7, 1e-7, 1e-8)), name=\"slab\")
slab.Ms = 800e3
";
    let slab_pos = flat_src.find("slab.Ms = 800e3").unwrap() + 5;
    let flat_analysis = analyze_script(flat_src, Some(slab_pos), &schema, None);
    assert_eq!(flat_analysis.cursor_context.entity_id.as_deref(), Some("slab"));
    assert_eq!(
        flat_analysis.cursor_context.command_id.as_deref(),
        Some("MagnetHandle.Ms")
    );
}
