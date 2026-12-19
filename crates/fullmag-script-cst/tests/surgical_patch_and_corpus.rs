//! Comprehensive tests for `fullmag-script-cst` (Plan C Task 4):
//! - Review Focus #2: `**kwargs` guard & alias-pair handling (`dt`/`fix_dt`, `tolA`/`tolT`, `hmax`/`maximum_element_size`),
//! - Review Focus #3: quote style, numeric notation (`800e3`, `50_000`, `1e-04`), unit-scaled `20 * NM -> 25 * NM`,
//!   polymorphic `Box`/`b_ext`, CRLF/LF & BOM preservation, inline `#` comments, `;` statements, `.translate()` CSG chains,
//! - Deterministic insertion anchors (`StudyBuilder`, `DefBuild`, `FlatModule`, `# %%` cells, `if __name__`),
//! - 10-surface safe entity delete scanner & cascade confirmation gate,
//! - `PatchMode::RebaseCheck` & `apply_text_edits` fail-closed validation,
//! - Corpus regressions across all 5 real `examples/*.py` scripts.

use std::path::PathBuf;

use serde_json::{json, Value};

use fullmag_script_cst::{
    analyze_script, analyze_script_with_path, apply_text_edits, compute_surgical_patch,
    compute_surgical_patch_with_schema, join_provenance, join_provenance_for_file,
    resolve_insertion_anchor, scan_delete_references, AnchorKind, ByteRange, ConstEditStrategy,
    DeleteReferenceSurface, DetectedStyle, DomainFragmentProvider, DslSchema, EditabilityClass,
    LineEnding, NoopFragmentProvider, PatchMode, RuntimeCallSite, RuntimeStackClass, ScenePatchOp,
    ScriptEntityBinding, ScriptSurface, TextEdit, MU0_SI,
};

fn load_example(name: &str) -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("examples")
        .join(name);
    std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("failed to read example {}: {e}", path.display()))
}

fn task4_schema() -> DslSchema {
    let raw = r#"{
        "schema_version": "dsl_schema.v1",
        "schema_sha256": "task4-test",
        "commands": {
            "study.stages.add_run": {
                "id": "study.stages.add_run",
                "name": "add_run",
                "owner": "StudyStagesBuilder",
                "domain": "stages",
                "surface": ["study"],
                "params": [
                    { "name": "until", "unit": "s", "required": true },
                    { "name": "dt", "unit": "s", "alias_of": "dt" },
                    { "name": "fix_dt", "unit": "s", "alias_of": "dt" }
                ]
            },
            "study.stages.add_relax": {
                "id": "study.stages.add_relax",
                "name": "add_relax",
                "owner": "StudyStagesBuilder",
                "domain": "stages",
                "surface": ["study"],
                "params": [
                    { "name": "algorithm" },
                    { "name": "tolA", "unit": "A/m", "alias_of": "tolA" },
                    { "name": "tolT", "unit": "T", "alias_of": "tolA" },
                    { "name": "max_steps" }
                ]
            },
            "MagnetHandle.mesh": {
                "id": "MagnetHandle.mesh",
                "name": "mesh",
                "owner": "MagnetHandle",
                "domain": "mesh",
                "surface": ["study"],
                "params": [
                    { "name": "maximum_element_size", "unit": "m", "alias_of": "maximum_element_size" },
                    { "name": "hmax", "unit": "m", "alias_of": "maximum_element_size" },
                    { "name": "minimum_element_size", "unit": "m", "alias_of": "minimum_element_size" },
                    { "name": "hmin", "unit": "m", "alias_of": "minimum_element_size" }
                ]
            }
        }
    }"#;
    DslSchema::from_json_str_enriched(raw).expect("task4 schema must parse")
}

struct MockFragmentProvider;

impl DomainFragmentProvider for MockFragmentProvider {
    fn render_fragment(
        &self,
        domain: &str,
        payload: &Value,
        surface: ScriptSurface,
        style: &DetectedStyle,
    ) -> Result<String, String> {
        let q = style.quote_style.as_char();
        let name = payload
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("new_entity");
        // Uses Python's canonical 9 domain keys (`geometry_materials`, `stages`, etc.).
        match (domain, surface) {
            ("geometry_materials", ScriptSurface::StudyBuilder | ScriptSurface::DefBuild) => {
                let sv = style.study_var.as_deref().unwrap_or("study");
                let fm = &style.fm_alias;
                Ok(format!(
                    "{name} = {sv}.geometry({fm}.Box(size=(100e-9, 50e-9, 10e-9), name={q}{name}{q}), name={q}{name}{q})"
                ))
            }
            ("stages", ScriptSurface::StudyBuilder | ScriptSurface::DefBuild) => {
                let sv = style.study_var.as_deref().unwrap_or("study");
                Ok(format!("{sv}.stages.add_run(until=1e-9, stage_id={q}{name}{q})"))
            }
            ("geometry_materials", ScriptSurface::FlatModule) => {
                let fm = &style.fm_alias;
                Ok(format!(
                    "{name} = {fm}.add_magnet({fm}.Box(size=(100e-9, 50e-9, 10e-9)), name={q}{name}{q})"
                ))
            }
            _ => Err(format!("unsupported mock domain `{domain}`")),
        }
    }
}

fn find_line_number(source: &str, needle: &str) -> usize {
    source
        .lines()
        .position(|l| l.contains(needle))
        .unwrap_or_else(|| panic!("needle `{needle}` not found in source"))
        + 1
}

#[test]
fn local_rule_canonical_by_id_keeps_independent_owners_and_detects_rebinding() {
    let src = concat!(
        "import fullmag as fm\nstudy = fm.study('rules')\n",
        "study.objects.mesh.by_id('alpha').local_rule(id='q', name='A', hmax=6e-9, target={'kind': 'object'})\n",
        "study.objects.mesh.by_id('bravo').local_rule(id='q', name='B', hmax=4e-9, target={'kind': 'object'})\n",
    );
    let analysis = analyze_script(src, None, &DslSchema::default(), None);
    let patch = |source: &str| compute_surgical_patch(
        source, &[ScenePatchOp::UpdateValue {
            scope: "base".into(),
            entity_id: Some("bravo".into()),
            field_path: "local_rule.q.hmax".into(),
            value: json!(2e-9),
            const_strategy: ConstEditStrategy::Protect,
            force_override: false,
        }], &analysis.bindings, PatchMode::RebaseCheck, &[], &NoopFragmentProvider,
    );
    let edited = patch(src);
    assert_eq!(edited.applied_ops, 1, "{:?}", edited.unpatchable);
    let output = edited.patched_source.unwrap();
    assert!(output.contains("name='A', hmax=6e-9"));
    assert!(!output.contains("name='B', hmax=4e-9"));
    assert_eq!(patch(&src.replace("'bravo'", "'delta'")).applied_ops, 0);
}

#[test]
fn local_rule_cst_edits_the_selected_id_and_rejects_stale_bindings() {
    let src = concat!(
        "import fullmag as fm\nstudy = fm.study('rules')\n",
        "film = study.geometry(fm.Box(1e-7, 1e-7, 1e-8), name='film')\n",
        "film.mesh.local_rule(id='first', name='A', hmax=6e-9, target={'kind': 'object'})\n",
        "film.mesh.local_rule(id='other', name='B', hmax=4e-9, target={'kind': 'cad', ",
        "'level': 'edge', 'mode': 'manual', 'include': ['edge-id'], 'exclude': ['seam-id'], ",
        "'scope': 'both', 'angle_deg': 30.0, 'growth': 1.25, 'thickness': 3e-9, 'hmin': 1e-9})  # keep\n",
    );
    let analysis = analyze_script(src, None, &DslSchema::default(), None);
    let binding = analysis.bindings.iter()
        .find(|b| b.field_path == "local_rule.other.hmax").unwrap();
    let patch = |source: &str| compute_surgical_patch(
        source, &[ScenePatchOp::UpdateValue {
            scope: binding.scope.clone(),
            entity_id: binding.entity_id.clone(),
            field_path: binding.field_path.clone(),
            value: json!(2e-9),
            const_strategy: ConstEditStrategy::Protect,
            force_override: false,
        }], &analysis.bindings, PatchMode::RebaseCheck, &[], &NoopFragmentProvider,
    );
    let edited = patch(src);
    assert_eq!(edited.applied_ops, 1, "{:?}", edited.unpatchable);
    let restored = edited.patched_source.unwrap();
    assert!(restored.contains("id='first', name='A', hmax=6e-9"));
    assert_eq!(restored.split("target={'kind': 'cad'").nth(1), src.split("target={'kind': 'cad'").nth(1));
    assert!(restored.contains("'include': ['edge-id'], 'exclude': ['seam-id']"));
    assert!(restored.contains("  # keep"));
    let updated = analyze_script(&restored, None, &DslSchema::default(), None);
    let target = updated.bindings.iter().find(|b| b.field_path == "local_rule.other.hmax").unwrap();
    assert_eq!(target.evaluated_value, Some(json!(2e-9)));
    let stale = patch(&src.replace("'other'", "'third'"));
    assert_eq!(stale.applied_ops, 0);
    assert!(!stale.rebase_safe || !stale.unpatchable.is_empty());
}

#[test]
fn format_preservation_quotes_numbers_unit_scaled_comments_crlf_and_bom() {
    // 1. CRLF script with single quotes, scientific notation, underscore ints, unit scaling,
    // inline comments, and `;`-separated statements.
    let lf_src = concat!(
        "import fullmag as fm\n",
        "NM = 1e-9\n",
        "study = fm.study('demo')\n",
        "film = study.geometry(fm.Box(size=(300 * NM, 100 * NM, 20 * NM), name='film'), name='film')\n",
        "film.Ms = 800e3  # saturation magnetization\n",
        "film.alpha = 0.01; film.Aex = 13e-12  # exchange\n",
        "film.mesh(maximum_element_size=20 * NM, order=1)\n",
        "study.stages.add_relax(algorithm='llg_overdamped', max_steps=50_000, tolA=1e-04)\n",
    );
    let crlf_src = lf_src.replace('\n', "\r\n");

    let analysis = analyze_script(&crlf_src, None, &DslSchema::default(), None);
    assert_eq!(analysis.style.line_ending, LineEnding::Crlf);
    assert!(!analysis.style.has_bom);

    let ops = vec![
        ScenePatchOp::UpdateValue {
            scope: "base".into(),
            entity_id: Some("film".into()),
            field_path: "Ms".into(),
            value: json!(950_000.0),
            const_strategy: ConstEditStrategy::Protect,
            force_override: false,
        },
        ScenePatchOp::UpdateValue {
            scope: "base".into(),
            entity_id: Some("film".into()),
            field_path: "Aex".into(),
            value: json!(15e-12),
            const_strategy: ConstEditStrategy::Protect,
            force_override: false,
        },
        ScenePatchOp::UpdateValue {
            scope: "base".into(),
            entity_id: Some("film".into()),
            field_path: "mesh.maximum_element_size".into(),
            value: json!(25e-9),
            const_strategy: ConstEditStrategy::Protect,
            force_override: false,
        },
        ScenePatchOp::UpdateValue {
            scope: "stage:0".into(),
            entity_id: None,
            field_path: "add_relax.algorithm".into(),
            value: json!("minimize"),
            const_strategy: ConstEditStrategy::Protect,
            force_override: false,
        },
        ScenePatchOp::UpdateValue {
            scope: "stage:0".into(),
            entity_id: None,
            field_path: "add_relax.max_steps".into(),
            value: json!(75_000),
            const_strategy: ConstEditStrategy::Protect,
            force_override: false,
        },
        ScenePatchOp::UpdateValue {
            scope: "stage:0".into(),
            entity_id: None,
            field_path: "add_relax.tolA".into(),
            value: json!(5e-4),
            const_strategy: ConstEditStrategy::Protect,
            force_override: false,
        },
    ];

    let res = compute_surgical_patch(
        &crlf_src,
        &ops,
        &analysis.bindings,
        PatchMode::RebaseCheck,
        &[],
        &NoopFragmentProvider,
    );
    assert!(res.unpatchable.is_empty(), "unexpected unpatchable: {:?}", res.unpatchable);
    assert!(res.rebase_safe, "conflicts: {:?}", res.rebase_conflicts);
    assert_eq!(res.applied_ops, 6);

    let patched = res.patched_source.expect("patched_source");
    // Must not introduce BOM and must preserve CRLF exclusively.
    assert!(!patched.starts_with('\u{feff}'));
    assert!(patched.contains("\r\n"));
    let without_crlf = patched.replace("\r\n", "");
    assert!(!without_crlf.contains('\n'), "stray LF found in CRLF file");

    // Verify exact style-preserved edits and untouched inline comments / `;` neighbor.
    assert!(patched.contains("film.Ms = 950e3  # saturation magnetization\r\n"));
    assert!(patched.contains("film.alpha = 0.01; film.Aex = 15e-12  # exchange\r\n"));
    assert!(patched.contains("maximum_element_size=25 * NM"));
    assert!(patched.contains("algorithm='minimize'"), "single quotes must be preserved");
    assert!(patched.contains("max_steps=75_000"), "underscore int grouping must be preserved");
    assert!(patched.contains("tolA=5e-04"), "zero-padded scientific exponent must be preserved");

    // 2. IEEE-754 division dust elimination (`2.9e-9 / 1e-9` -> `2.9 * NM`, never `2.9000000000000004 * NM`).
    let dust_op = vec![ScenePatchOp::UpdateValue {
        scope: "base".into(),
        entity_id: Some("film".into()),
        field_path: "mesh.maximum_element_size".into(),
        value: json!(2.9e-9),
        const_strategy: ConstEditStrategy::Protect,
        force_override: false,
    }];
    let dust_res = compute_surgical_patch(
        &crlf_src,
        &dust_op,
        &analysis.bindings,
        PatchMode::Preview,
        &[],
        &NoopFragmentProvider,
    );
    let dust_patched = dust_res.patched_source.unwrap();
    assert!(
        dust_patched.contains("maximum_element_size=2.9 * NM"),
        "expected dust-free 2.9 * NM, got:\n{dust_patched}"
    );

    // 3. UTF-8 BOM preservation when BOM IS present in original source.
    let bom_src = format!("\u{feff}{lf_src}");
    let bom_analysis = analyze_script(&bom_src, None, &DslSchema::default(), None);
    assert!(bom_analysis.style.has_bom);
    assert!(!bom_analysis.has_syntax_errors);

    let bom_res = compute_surgical_patch(
        &bom_src,
        &[ops[0].clone(), ops[2].clone()],
        &bom_analysis.bindings,
        PatchMode::RebaseCheck,
        &[],
        &NoopFragmentProvider,
    );
    assert!(bom_res.rebase_safe);
    let bom_patched = bom_res.patched_source.unwrap();
    assert!(bom_patched.starts_with('\u{feff}'), "BOM must be preserved");
    assert!(bom_patched.contains("film.Ms = 950e3  # saturation magnetization\n"));
    assert!(bom_patched.contains("maximum_element_size=25 * NM"));
}

#[test]
fn polymorphic_box_and_b_ext_in_place_updates() {
    let src = concat!(
        "import fullmag as fm\n",
        "NM = 1e-9\n",
        "study = fm.study(\"poly\")\n",
        "a = study.geometry(fm.Box(300 * NM, 100 * NM, 20 * NM), name=\"a\")\n",
        "b = study.geometry(fm.Box((300 * NM, 100 * NM, 20 * NM)), name=\"b\")\n",
        "c = study.geometry(fm.Box(size=(300 * NM, 100 * NM, 20 * NM)), name=\"c\")\n",
        "study.b_ext(0, 1, 0)\n",
    );

    let trace = vec![
        RuntimeCallSite {
            scope: "base".into(),
            entity_id: Some("a".into()),
            field_path: "geometry.size".into(),
            file: "poly.py".into(),
            f_lineno: 4,
            callee_name: "Box".into(),
            line_ordinal: 0,
            stack_class: RuntimeStackClass::DirectModule,
            user_stack: vec![],
            evaluated_value: Some(json!([300e-9, 100e-9, 20e-9])),
        },
        RuntimeCallSite {
            scope: "base".into(),
            entity_id: Some("b".into()),
            field_path: "geometry.size".into(),
            file: "poly.py".into(),
            f_lineno: 5,
            callee_name: "Box".into(),
            line_ordinal: 0,
            stack_class: RuntimeStackClass::DirectModule,
            user_stack: vec![],
            evaluated_value: Some(json!([300e-9, 100e-9, 20e-9])),
        },
        RuntimeCallSite {
            scope: "base".into(),
            entity_id: Some("c".into()),
            field_path: "geometry.size".into(),
            file: "poly.py".into(),
            f_lineno: 6,
            callee_name: "Box".into(),
            line_ordinal: 0,
            stack_class: RuntimeStackClass::DirectModule,
            user_stack: vec![],
            evaluated_value: Some(json!([300e-9, 100e-9, 20e-9])),
        },
        RuntimeCallSite {
            scope: "base".into(),
            entity_id: None,
            field_path: "b_ext".into(),
            file: "poly.py".into(),
            f_lineno: 7,
            callee_name: "b_ext".into(),
            line_ordinal: 0,
            stack_class: RuntimeStackClass::DirectModule,
            user_stack: vec![],
            evaluated_value: Some(json!([0.0, 1.0, 0.0])),
        },
    ];

    let bindings = join_provenance(src, &DslSchema::default(), &trace);
    assert_eq!(bindings.len(), 4);
    assert!(matches!(
        bindings[0].editability,
        EditabilityClass::UnitScaledLiteral { .. }
    ));
    assert!(matches!(
        bindings[1].editability,
        EditabilityClass::UnitScaledLiteral { .. }
    ));
    assert!(matches!(
        bindings[2].editability,
        EditabilityClass::UnitScaledLiteral { .. }
    ));
    assert_eq!(bindings[3].editability, EditabilityClass::Literal);

    let ops = vec![
        ScenePatchOp::UpdateValue {
            scope: "base".into(),
            entity_id: Some("a".into()),
            field_path: "geometry.size".into(),
            value: json!([350e-9, 100e-9, 25e-9]),
            const_strategy: ConstEditStrategy::Protect,
            force_override: false,
        },
        ScenePatchOp::UpdateValue {
            scope: "base".into(),
            entity_id: Some("b".into()),
            field_path: "geometry.size".into(),
            value: json!([350e-9, 100e-9, 25e-9]),
            const_strategy: ConstEditStrategy::Protect,
            force_override: false,
        },
        ScenePatchOp::UpdateValue {
            scope: "base".into(),
            entity_id: Some("c".into()),
            field_path: "geometry.size".into(),
            value: json!([350e-9, 100e-9, 25e-9]),
            const_strategy: ConstEditStrategy::Protect,
            force_override: false,
        },
        ScenePatchOp::UpdateValue {
            scope: "base".into(),
            entity_id: None,
            field_path: "b_ext".into(),
            value: json!([0, 2, 0]),
            const_strategy: ConstEditStrategy::Protect,
            force_override: false,
        },
    ];

    let res = compute_surgical_patch(
        src,
        &ops,
        &bindings,
        PatchMode::RebaseCheck,
        &[],
        &NoopFragmentProvider,
    );
    assert!(res.unpatchable.is_empty(), "{:?}", res.unpatchable);
    assert!(res.rebase_safe);
    let patched = res.patched_source.unwrap();
    // 3-positional Box keeps 3-positional form & `* NM` (never rewritten to `size=`).
    assert!(patched.contains("fm.Box(350 * NM, 100 * NM, 25 * NM)"));
    assert!(patched.contains("fm.Box((350 * NM, 100 * NM, 25 * NM))"));
    assert!(patched.contains("fm.Box(size=(350 * NM, 100 * NM, 25 * NM))"));
    assert!(patched.contains("study.b_ext(0, 2, 0)"));
}

#[test]
fn single_const_ref_protect_edit_definition_and_override_locally() {
    // Symbol `MS_EDGE` intentionally contains both `_` and `E` to guard against
    // numeric formatter misinterpreting identifier characters as numeric style!
    let src = concat!(
        "import fullmag as fm\n",
        "MS_EDGE = 800e3\n",
        "study = fm.study(\"const_test\")\n",
        "film = study.geometry(fm.Box(1e-7, 1e-7, 1e-8), name=\"film\")\n",
        "film.Ms = MS_EDGE\n",
        "film2 = study.geometry(fm.Box(1e-7, 1e-7, 1e-8), name=\"film2\")\n",
        "film2.Ms = MS_EDGE\n",
    );
    let analysis = analyze_script(src, None, &DslSchema::default(), None);

    // 1. Protect (default) -> blocked as SingleConstRef with usage_count == 2.
    let protect_res = compute_surgical_patch(
        src,
        &[ScenePatchOp::UpdateValue {
            scope: "base".into(),
            entity_id: Some("film".into()),
            field_path: "Ms".into(),
            value: json!(950_000.0),
            const_strategy: ConstEditStrategy::Protect,
            force_override: false,
        }],
        &analysis.bindings,
        PatchMode::Preview,
        &[],
        &NoopFragmentProvider,
    );
    assert_eq!(protect_res.applied_ops, 0);
    assert_eq!(protect_res.unpatchable.len(), 1);
    assert!(matches!(
        &protect_res.unpatchable[0].editability,
        EditabilityClass::SingleConstRef { symbol, usage_count: 2, .. } if symbol == "MS_EDGE"
    ));
    assert_eq!(protect_res.patched_source.as_deref(), Some(src));

    // 2. EditDefinition -> edits `MS_EDGE = 800e3` to `MS_EDGE = 950e3`, leaving usages intact.
    let def_res = compute_surgical_patch(
        src,
        &[ScenePatchOp::UpdateValue {
            scope: "base".into(),
            entity_id: Some("film".into()),
            field_path: "Ms".into(),
            value: json!(950_000.0),
            const_strategy: ConstEditStrategy::EditDefinition,
            force_override: false,
        }],
        &analysis.bindings,
        PatchMode::RebaseCheck,
        &[],
        &NoopFragmentProvider,
    );
    assert!(def_res.rebase_safe);
    let def_patched = def_res.patched_source.unwrap();
    assert!(def_patched.contains("MS_EDGE = 950e3\n"));
    assert!(def_patched.contains("film.Ms = MS_EDGE\n"));
    assert!(def_patched.contains("film2.Ms = MS_EDGE\n"));

    // 3. OverrideLocally -> edits ONLY `film.Ms = MS_EDGE` -> `film.Ms = 950e3` (inheriting `800e3` style).
    let local_res = compute_surgical_patch(
        src,
        &[ScenePatchOp::UpdateValue {
            scope: "base".into(),
            entity_id: Some("film".into()),
            field_path: "Ms".into(),
            value: json!(950_000.0),
            const_strategy: ConstEditStrategy::OverrideLocally,
            force_override: false,
        }],
        &analysis.bindings,
        PatchMode::RebaseCheck,
        &[],
        &NoopFragmentProvider,
    );
    assert!(local_res.rebase_safe);
    let local_patched = local_res.patched_source.unwrap();
    assert!(local_patched.contains("MS_EDGE = 800e3\n"));
    assert!(local_patched.contains("film.Ms = 950e3\n"));
    assert!(local_patched.contains("film2.Ms = MS_EDGE\n"));
}

#[test]
fn review_focus_2_kwargs_splat_guard_and_alias_pairs() {
    let schema = task4_schema();

    // 1. `**kwargs` splat guard: never inject a kwarg into a call that unpacks `**params`.
    let splat_src = concat!(
        "import fullmag as fm\n",
        "study = fm.study(\"splat\")\n",
        "wg = study.geometry(fm.Box(1e-7, 1e-7, 1e-8), name=\"wg\")\n",
        "cfg = {\"kind\": \"box\", \"params\": {\"maximum_element_size\": 6e-9}}\n",
        "wg.mesh.size_field(cfg[\"kind\"], **cfg[\"params\"])\n",
    );
    let splat_analysis = analyze_script(splat_src, None, &schema, None);
    let splat_binding = splat_analysis
        .bindings
        .iter()
        .find(|b| b.field_path == "size_field.**kwargs")
        .expect("expected **kwargs binding");

    let splat_res = compute_surgical_patch_with_schema(
        splat_src,
        &[ScenePatchOp::SetKwarg {
            scope: splat_binding.scope.clone(),
            entity_id: splat_binding.entity_id.clone(),
            field_path: splat_binding.field_path.clone(),
            param_name: "maximum_element_size".into(),
            value: json!(8e-9),
            switch_alias: false,
            const_strategy: ConstEditStrategy::Protect,
            force_override: false,
        }],
        &splat_analysis.bindings,
        PatchMode::Preview,
        &[],
        &NoopFragmentProvider,
        &schema,
    );
    assert_eq!(splat_res.applied_ops, 0);
    assert_eq!(splat_res.unpatchable.len(), 1);
    assert_eq!(
        splat_res.unpatchable[0].editability,
        EditabilityClass::UnpackedKwargs
    );
    assert_eq!(splat_res.patched_source.as_deref(), Some(splat_src));

    // 2. Alias pairs: `dt`/`fix_dt`, `tolA`/`tolT`, `hmax`/`maximum_element_size`.
    let alias_src = concat!(
        "import fullmag as fm\n",
        "NM = 1e-9\n",
        "study = fm.study(\"aliases\")\n",
        "film = study.geometry(fm.Box(1e-7, 1e-7, 1e-8), name=\"film\")\n",
        "film.mesh(hmax=20 * NM, hmin=2 * NM)\n",
        "study.stages.add_run(until=2e-9, dt=1e-13)\n",
        "study.stages.add_relax(algorithm=\"llg_overdamped\", tolA=1e-4)\n",
    );
    let alias_analysis = analyze_script(alias_src, None, &schema, None);

    // 2a. `switch_alias: false` edits existing `dt` in place without creating duplicate `fix_dt`.
    let keep_alias_res = compute_surgical_patch_with_schema(
        alias_src,
        &[ScenePatchOp::SetKwarg {
            scope: "stage:0".into(),
            entity_id: None,
            field_path: "stages.until".into(),
            param_name: "fix_dt".into(),
            value: json!(2e-13),
            switch_alias: false,
            const_strategy: ConstEditStrategy::Protect,
            force_override: false,
        }],
        &alias_analysis.bindings,
        PatchMode::RebaseCheck,
        &[],
        &NoopFragmentProvider,
        &schema,
    );
    assert!(keep_alias_res.rebase_safe);
    let keep_patched = keep_alias_res.patched_source.unwrap();
    assert!(keep_patched.contains("study.stages.add_run(until=2e-9, dt=2e-13)"));
    assert!(!keep_patched.contains("fix_dt="));

    // 2b. `switch_alias: true` atomically renames `dt -> fix_dt`, `tolA -> tolT`, `hmax -> maximum_element_size`.
    let switch_res = compute_surgical_patch_with_schema(
        alias_src,
        &[
            ScenePatchOp::SetKwarg {
                scope: "base".into(),
                entity_id: Some("film".into()),
                field_path: "mesh.hmax".into(),
                param_name: "maximum_element_size".into(),
                value: json!(25e-9),
                switch_alias: true,
                const_strategy: ConstEditStrategy::Protect,
                force_override: false,
            },
            ScenePatchOp::SetKwarg {
                scope: "stage:0".into(),
                entity_id: None,
                field_path: "stages.until".into(),
                param_name: "fix_dt".into(),
                value: json!(2e-13),
                switch_alias: true,
                const_strategy: ConstEditStrategy::Protect,
                force_override: false,
            },
            ScenePatchOp::SetKwarg {
                scope: "stage:1".into(),
                entity_id: None,
                field_path: "stages.algorithm".into(),
                param_name: "tolT".into(),
                value: json!(5e-5),
                switch_alias: true,
                const_strategy: ConstEditStrategy::Protect,
                force_override: false,
            },
        ],
        &alias_analysis.bindings,
        PatchMode::RebaseCheck,
        &[],
        &NoopFragmentProvider,
        &schema,
    );
    assert!(switch_res.rebase_safe, "{:?}", switch_res.rebase_conflicts);
    let switched = switch_res.patched_source.unwrap();
    assert!(switched.contains("film.mesh(maximum_element_size=25 * NM, hmin=2 * NM)"));
    assert!(!switched.contains("hmax="));
    assert!(switched.contains("study.stages.add_run(until=2e-9, fix_dt=2e-13)"));

    // Parse the patched CST and check exact `keyword_argument` names (`fix_dt` present, `dt` absent;
    // `tolT` present, `tolA` absent) rather than substring `!contains("dt=")` which matches `"fix_dt="`.
    let switched_cst = analyze_script(&switched, None, &schema, None);
    let run_cmd = switched_cst
        .commands
        .iter()
        .find(|c| c.callee == "study.stages.add_run")
        .expect("add_run command must parse cleanly");
    assert!(run_cmd.args.iter().any(|a| a.name.as_deref() == Some("fix_dt")));
    assert!(!run_cmd.args.iter().any(|a| a.name.as_deref() == Some("dt")));
    let relax_cmd = switched_cst
        .commands
        .iter()
        .find(|c| c.callee == "study.stages.add_relax")
        .expect("add_relax command must parse cleanly");
    assert!(relax_cmd.args.iter().any(|a| a.name.as_deref() == Some("tolT")));
    assert!(!relax_cmd.args.iter().any(|a| a.name.as_deref() == Some("tolA")));

    // 3. Contradictory duplicate aliases (`dt` AND `fix_dt` already in call): setting `fix_dt` removes `dt`.
    let dup_src = concat!(
        "import fullmag as fm\n",
        "study = fm.study(\"dup\")\n",
        "study.stages.add_run(until=2e-9, dt=1e-13, fix_dt=2e-13)\n",
    );
    let dup_analysis = analyze_script(dup_src, None, &schema, None);
    let dup_res = compute_surgical_patch_with_schema(
        dup_src,
        &[ScenePatchOp::SetKwarg {
            scope: "stage:0".into(),
            entity_id: None,
            field_path: "stages.until".into(),
            param_name: "fix_dt".into(),
            value: json!(3e-13),
            switch_alias: false,
            const_strategy: ConstEditStrategy::Protect,
            force_override: false,
        }],
        &dup_analysis.bindings,
        PatchMode::RebaseCheck,
        &[],
        &NoopFragmentProvider,
        &schema,
    );
    assert!(dup_res.rebase_safe);
    let dup_patched = dup_res.patched_source.unwrap();
    assert!(
        dup_patched.contains("study.stages.add_run(until=2e-9, fix_dt=3e-13)"),
        "expected conflicting `dt` removed, got:\n{dup_patched}"
    );
}

#[test]
fn optional_kwarg_insertion_and_removal_single_and_multiline() {
    let src = concat!(
        "import fullmag as fm\n",
        "study = fm.study(\"kwargs\")\n",
        "study.solver(integrator=\"rk45\")\n",
        "study.stages.add_relax(\n",
        "    algorithm=\"llg_overdamped\",  # keep comment\n",
        "    max_steps=5000,  # trailing comma + comment\n",
        ")\n",
        "study.stages.add_run(\n",
        "    until=2e-9  # no trailing comma + comment\n",
        ")\n",
        "study.stages.add_minimize(\n",
        "    method=\"bb\",\n",
        "    tolA=1e-4)\n",
    );
    let analysis = analyze_script(src, None, &DslSchema::default(), None);

    // Insert kwargs across all 4 call styles.
    let insert_ops = vec![
        ScenePatchOp::SetKwarg {
            scope: "base".into(),
            entity_id: None,
            field_path: "solver.integrator".into(),
            param_name: "dt".into(),
            value: json!(1e-13),
            switch_alias: false,
            const_strategy: ConstEditStrategy::Protect,
            force_override: false,
        },
        ScenePatchOp::SetKwarg {
            scope: "stage:0".into(),
            entity_id: None,
            field_path: "add_relax.algorithm".into(),
            param_name: "tolA".into(),
            value: json!(1e-4),
            switch_alias: false,
            const_strategy: ConstEditStrategy::Protect,
            force_override: false,
        },
        ScenePatchOp::SetKwarg {
            scope: "stage:1".into(),
            entity_id: None,
            field_path: "add_run.until".into(),
            param_name: "dt".into(),
            value: json!(1e-12),
            switch_alias: false,
            const_strategy: ConstEditStrategy::Protect,
            force_override: false,
        },
        ScenePatchOp::SetKwarg {
            scope: "stage:2".into(),
            entity_id: None,
            field_path: "add_minimize.method".into(),
            param_name: "max_steps".into(),
            value: json!(200),
            switch_alias: false,
            const_strategy: ConstEditStrategy::Protect,
            force_override: false,
        },
    ];
    let ins_res = compute_surgical_patch(
        src,
        &insert_ops,
        &analysis.bindings,
        PatchMode::RebaseCheck,
        &[],
        &NoopFragmentProvider,
    );
    assert!(ins_res.unpatchable.is_empty(), "{:?}", ins_res.unpatchable);
    assert!(ins_res.rebase_safe, "{:?}", ins_res.rebase_conflicts);
    let ins_patched = ins_res.patched_source.unwrap();
    assert!(ins_patched.contains("study.solver(integrator=\"rk45\", dt=1e-13)"));
    assert!(ins_patched.contains("    max_steps=5000,  # trailing comma + comment\n    tolA=0.0001,\n)"));
    assert!(ins_patched.contains("    until=2e-9,  # no trailing comma + comment\n    dt=1e-12\n)"));
    assert!(
        ins_patched.contains("    tolA=1e-4,\n    max_steps=200)"),
        "closing paren sharing last-arg line must stay after inserted kwarg:\n{ins_patched}"
    );

    // Remove kwargs from single-line, multiline full-line, closing-paren-shared line, and absent (no-op).
    let ins_analysis = analyze_script(&ins_patched, None, &DslSchema::default(), None);
    let rem_ops = vec![
        ScenePatchOp::RemoveKwarg {
            scope: "base".into(),
            entity_id: None,
            field_path: "solver.integrator".into(),
            param_name: "dt".into(),
        },
        ScenePatchOp::RemoveKwarg {
            scope: "stage:0".into(),
            entity_id: None,
            field_path: "add_relax.algorithm".into(),
            param_name: "tolA".into(),
        },
        ScenePatchOp::RemoveKwarg {
            scope: "stage:2".into(),
            entity_id: None,
            field_path: "add_minimize.method".into(),
            param_name: "max_steps".into(),
        },
        ScenePatchOp::RemoveKwarg {
            scope: "stage:1".into(),
            entity_id: None,
            field_path: "add_run.until".into(),
            param_name: "nonexistent".into(),
        },
    ];
    let rem_res = compute_surgical_patch(
        &ins_patched,
        &rem_ops,
        &ins_analysis.bindings,
        PatchMode::RebaseCheck,
        &[],
        &NoopFragmentProvider,
    );
    assert!(rem_res.rebase_safe, "{:?}", rem_res.rebase_conflicts);
    let rem_patched = rem_res.patched_source.unwrap();
    assert!(rem_patched.contains("study.solver(integrator=\"rk45\")"));
    assert!(rem_patched.contains("    algorithm=\"llg_overdamped\",  # keep comment\n"));
    assert!(rem_patched.contains("    max_steps=5000,  # trailing comma + comment\n)"));
    assert!(rem_patched.contains("    tolA=1e-4,\n)"), "closing paren must survive removal:\n{rem_patched}");
}

#[test]
fn translate_chain_wrap_update_unwrap_and_option_a_guard() {
    // 1. Wrap binary CSG `a - b` -> `(a - b).translate(...)` and unwrap wrapper `study.geometry(box)` safely.
    let src = concat!(
        "import fullmag as fm\n",
        "NM = 1e-9\n",
        "study = fm.study(\"tr\")\n",
        "outer = fm.Cylinder(radius=150 * NM, height=50 * NM)\n",
        "inner = fm.Cylinder(radius=50 * NM, height=50 * NM)\n",
        "ring = study.geometry(outer - inner, name=\"ring\")\n",
        "box = study.geometry(fm.Box(size=(100 * NM, 100 * NM, 10 * NM)), name=\"box\")\n",
        "for i in range(2):\n",
        "    loop_box = study.geometry(fm.Box(1e-8, 1e-8, 1e-8), name=f\"lb_{i}\")\n",
    );

    let ring_expr_start = src.find("outer - inner").unwrap();
    let ring_expr_end = ring_expr_start + "outer - inner".len();
    let box_call_start = src.find("study.geometry(fm.Box(size=").unwrap();
    let box_call_end = src[box_call_start..].find('\n').unwrap() + box_call_start;
    let loop_expr_start = src.find("fm.Box(1e-8, 1e-8, 1e-8)").unwrap();
    let loop_expr_end = loop_expr_start + "fm.Box(1e-8, 1e-8, 1e-8)".len();

    let bindings = vec![
        ScriptEntityBinding {
            scope: "base".into(),
            entity_id: Some("ring".into()),
            field_path: "geometry.translation".into(),
            span: ByteRange::new(ring_expr_start, ring_expr_end),
            value_span: ByteRange::new(ring_expr_start, ring_expr_end),
            editability: EditabilityClass::ComplexExpr,
            evaluated_value: None,
            runtime_trace_index: None,
        },
        ScriptEntityBinding {
            scope: "base".into(),
            entity_id: Some("box".into()),
            field_path: "geometry.translation".into(),
            span: ByteRange::new(box_call_start, box_call_end),
            value_span: ByteRange::new(box_call_start, box_call_end),
            editability: EditabilityClass::Literal,
            evaluated_value: None,
            runtime_trace_index: None,
        },
        ScriptEntityBinding {
            scope: "base".into(),
            entity_id: Some("lb_0".into()),
            field_path: "geometry.translation".into(),
            span: ByteRange::new(loop_expr_start, loop_expr_end),
            value_span: ByteRange::new(loop_expr_start, loop_expr_end),
            editability: EditabilityClass::Literal,
            evaluated_value: None,
            runtime_trace_index: None,
        },
    ];

    let wrap_res = compute_surgical_patch(
        src,
        &[
            ScenePatchOp::SetTranslation {
                scope: "base".into(),
                entity_id: Some("ring".into()),
                field_path: "geometry.translation".into(),
                translation_m: [0.0, 0.0, 1e-7],
            },
            ScenePatchOp::SetTranslation {
                scope: "base".into(),
                entity_id: Some("box".into()),
                field_path: "geometry.translation".into(),
                translation_m: [1e-8, 0.0, 0.0],
            },
            ScenePatchOp::SetTranslation {
                scope: "base".into(),
                entity_id: Some("lb_0".into()),
                field_path: "geometry.translation".into(),
                translation_m: [1e-8, 0.0, 0.0],
            },
        ],
        &bindings,
        PatchMode::Preview,
        &[],
        &NoopFragmentProvider,
    );
    assert_eq!(wrap_res.applied_ops, 2);
    assert_eq!(wrap_res.unpatchable.len(), 1);
    assert_eq!(
        wrap_res.unpatchable[0].editability,
        EditabilityClass::LoopGenerated
    );

    let wrapped = wrap_res.patched_source.unwrap();
    assert!(
        wrapped.contains("study.geometry((outer - inner).translate((0.0, 0.0, 0.0000001)), name=\"ring\")")
            || wrapped.contains("study.geometry((outer - inner).translate((0.0, 0.0, 1e-7)), name=\"ring\")"),
        "expected wrapped CSG .translate, got:\n{wrapped}"
    );
    assert!(
        wrapped.contains("fm.Box(size=(100 * NM, 100 * NM, 10 * NM)).translate("),
        "expected wrapper call unwrapped to shape before .translate, got:\n{wrapped}"
    );

    // 2. Update existing `.translate((0.0, 0.0, 100 * NM))` preserving `* NM`, then unwrap on `[0, 0, 0]`.
    let existing = concat!(
        "import fullmag as fm\n",
        "NM = 1e-9\n",
        "study = fm.study(\"tr2\")\n",
        "ring = study.geometry((outer - inner).translate((0.0, 0.0, 100 * NM)), name=\"ring\")\n",
    );
    let tr_start = existing.find("(outer - inner).translate((0.0, 0.0, 100 * NM))").unwrap();
    let tr_end = tr_start + "(outer - inner).translate((0.0, 0.0, 100 * NM))".len();
    let tr_binding = vec![ScriptEntityBinding {
        scope: "base".into(),
        entity_id: Some("ring".into()),
        field_path: "geometry.translation".into(),
        span: ByteRange::new(tr_start, tr_end),
        value_span: ByteRange::new(tr_start, tr_end),
        editability: EditabilityClass::UnitScaledLiteral {
            factor_symbol: "NM".into(),
            scale_si: 1e-9,
        },
        evaluated_value: None,
        runtime_trace_index: None,
    }];

    let upd_res = compute_surgical_patch(
        existing,
        &[ScenePatchOp::SetTranslation {
            scope: "base".into(),
            entity_id: Some("ring".into()),
            field_path: "geometry.translation".into(),
            translation_m: [25e-9, 0.0, 150e-9],
        }],
        &tr_binding,
        PatchMode::RebaseCheck,
        &[],
        &NoopFragmentProvider,
    );
    assert!(upd_res.rebase_safe);
    let updated = upd_res.patched_source.unwrap();
    assert!(
        updated.contains(".translate((25 * NM, 0.0, 150 * NM))"),
        "expected unit-scaled translation update, got:\n{updated}"
    );

    let unwrap_res = compute_surgical_patch(
        existing,
        &[ScenePatchOp::SetTranslation {
            scope: "base".into(),
            entity_id: Some("ring".into()),
            field_path: "geometry.translation".into(),
            translation_m: [0.0, 0.0, 0.0],
        }],
        &tr_binding,
        PatchMode::RebaseCheck,
        &[],
        &NoopFragmentProvider,
    );
    assert!(unwrap_res.rebase_safe);
    let unwrapped = unwrap_res.patched_source.unwrap();
    assert!(
        unwrapped.contains("ring = study.geometry(outer - inner, name=\"ring\")"),
        "expected clean CSG paren + .translate unwrap, got:\n{unwrapped}"
    );
}

#[test]
fn insertion_anchors_study_def_build_flat_and_percent_cells() {
    // 1. StudyBuilder with `# %%` cell above `study.build_domain_mesh()` and stage section.
    let study_src = concat!(
        "import fullmag as fm\n",
        "study = fm.study('anch')\n",
        "film = study.geometry(fm.Box(size=(1e-7, 1e-7, 1e-8)), name='film')\n",
        "\n",
        "# %% Mesh\n",
        "study.build_domain_mesh()\n",
        "\n",
        "# %% Stages\n",
        "study.stages.add_relax(algorithm='llg_overdamped')\n",
    );
    let st_analysis = analyze_script(study_src, None, &DslSchema::default(), None);
    let geom_anchor = resolve_insertion_anchor(
        study_src,
        "geometry_materials",
        st_analysis.surface,
        &st_analysis.style,
    );
    assert_eq!(geom_anchor.kind, AnchorKind::BeforeBuildDomainMesh);
    // Must land BEFORE `# %% Mesh`, not inside the Mesh cell!
    let mesh_cell_pos = study_src.find("# %% Mesh").unwrap();
    assert_eq!(geom_anchor.byte_offset, mesh_cell_pos);

    let stage_anchor = resolve_insertion_anchor(
        study_src,
        "stages",
        st_analysis.surface,
        &st_analysis.style,
    );
    assert_eq!(stage_anchor.kind, AnchorKind::EndOfStageSection);

    // Coalescing two InsertEntity ops at the same geometry anchor + one stage insert.
    let ins_res = compute_surgical_patch(
        study_src,
        &[
            ScenePatchOp::InsertEntity {
                domain: "geometry_materials".into(),
                payload: json!({ "name": "pad_a" }),
            },
            ScenePatchOp::InsertEntity {
                domain: "geometry_materials".into(),
                payload: json!({ "name": "pad_b" }),
            },
            ScenePatchOp::InsertEntity {
                domain: "stages".into(),
                payload: json!({ "name": "pulse" }),
            },
        ],
        &st_analysis.bindings,
        PatchMode::RebaseCheck,
        &[],
        &MockFragmentProvider,
    );
    assert!(ins_res.rebase_safe, "{:?}", ins_res.rebase_conflicts);
    let patched = ins_res.patched_source.unwrap();
    let pos_a = patched.find("pad_a = study.geometry(").unwrap();
    let pos_b = patched.find("pad_b = study.geometry(").unwrap();
    let pos_mesh_hdr = patched.find("# %% Mesh").unwrap();
    let pos_relax = patched.find("study.stages.add_relax").unwrap();
    let pos_pulse = patched
        .find("study.stages.add_run(until=1e-9, stage_id='pulse')")
        .unwrap();
    assert!(pos_a < pos_b && pos_b < pos_mesh_hdr);
    assert!(pos_relax < pos_pulse);

    // 2a. DefBuild with local `study = fm.study(...)` and `return study.to_problem()`:
    // MUST resolve `ScriptSurface::DefBuild` (NOT module-level StudyBuilder!) and insert inside `def build()`
    // with 2-space body indent inherited.
    let def_study_src = concat!(
        "import fullmag as fm\n",
        "def build():\n",
        "  study = fm.study(\"def_study\")\n",
        "  strip = study.geometry(fm.Box(size=(1e-7, 1e-7, 1e-8), name=\"strip\"), name=\"strip\")\n",
        "  return study.to_problem()\n",
    );
    let def_analysis = analyze_script(def_study_src, None, &DslSchema::default(), None);
    assert_eq!(def_analysis.surface, ScriptSurface::DefBuild);
    let def_anchor = resolve_insertion_anchor(
        def_study_src,
        "geometry_materials",
        def_analysis.surface,
        &def_analysis.style,
    );
    assert_eq!(def_anchor.kind, AnchorKind::BeforeDefBuildReturn);
    assert_eq!(def_anchor.indent, "  ");

    let def_res = compute_surgical_patch(
        def_study_src,
        &[ScenePatchOp::InsertEntity {
            domain: "geometry_materials".into(),
            payload: json!({ "name": "cap" }),
        }],
        &def_analysis.bindings,
        PatchMode::RebaseCheck,
        &[],
        &MockFragmentProvider,
    );
    assert!(def_res.rebase_safe, "{:?}", def_res.rebase_conflicts);
    let def_patched = def_res.patched_source.unwrap();
    assert!(
        def_patched.contains(
            "  cap = study.geometry(fm.Box(size=(100e-9, 50e-9, 10e-9), name=\"cap\"), name=\"cap\")\n  return study.to_problem()"
        ),
        "got:\n{def_patched}"
    );

    // 2b. DefBuild returning explicit `fm.Problem(magnets=[...])` without StudyBuilder:
    // InsertEntity MUST fail closed as `Unpatchable` instead of emitting a dead unattached local!
    let def_problem_src = concat!(
        "import fullmag as fm\n",
        "def build():\n",
        "  strip = fm.Box(size=(1e-7, 1e-7, 1e-8), name=\"strip\")\n",
        "  return fm.Problem(name=\"p\", magnets=[])\n",
    );
    let def_prob_analysis = analyze_script(def_problem_src, None, &DslSchema::default(), None);
    assert_eq!(def_prob_analysis.surface, ScriptSurface::DefBuild);
    let def_prob_res = compute_surgical_patch(
        def_problem_src,
        &[ScenePatchOp::InsertEntity {
            domain: "geometry_materials".into(),
            payload: json!({ "name": "cap" }),
        }],
        &def_prob_analysis.bindings,
        PatchMode::Preview,
        &[],
        &MockFragmentProvider,
    );
    assert_eq!(def_prob_res.applied_ops, 0);
    assert_eq!(def_prob_res.unpatchable.len(), 1);
    assert_eq!(def_prob_res.patched_source.as_deref(), Some(def_problem_src));

    // 3. FlatModule surface: inserts before first `fm.relax(...)`.
    let flat_src = concat!(
        "import fullmag as fm\n",
        "film = fm.add_magnet(fm.Box(1e-7, 1e-7, 1e-8), name=\"film\")\n",
        "fm.relax()\n",
    );
    let flat_analysis = analyze_script(flat_src, None, &DslSchema::default(), None);
    assert_eq!(flat_analysis.surface, ScriptSurface::FlatModule);
    let flat_anchor = resolve_insertion_anchor(
        flat_src,
        "geometry_materials",
        flat_analysis.surface,
        &flat_analysis.style,
    );
    assert_eq!(flat_anchor.kind, AnchorKind::BeforeFirstStage);
}

#[test]
fn safe_delete_all_10_surfaces_and_cascade_gate() {
    let src = concat!(
        "import fullmag as fm\n",
        "study = fm.study(\"ten_surfaces\")\n",
        "film = study.geometry(fm.Box(1e-7, 1e-7, 1e-8), name=\"film\")\n",
        "film.Ms = 800e3\n",
        "film.frozen_spins = True\n",
        "other = study.geometry(fm.Box(1e-7, 1e-7, 1e-8), name=\"other\")\n",
        "study.add_rkky_coupling(\"film\", \"other\", J=-1e-3)\n",
        "study.add_field_drive(target=\"film\", amplitude=1e-3)\n",
        "study.add_planar_monitor(target=fm.FieldTarget.object(\"film\"))\n",
        "study.current_transport(domain=[fm.RegionRef(\"film\")])\n",
        "study.add_antenna_port_mode(source_object_id=\"film\")\n",
        "study.fdm(per_magnet={\"film\": (2e-9, 2e-9, 2e-9)})\n",
        "study.absorbing_boundary(target=\"film\")\n",
        "study.custom_hook(fm.RegionRef(\"film_edge\"))\n",
        "for m in (film,):\n",
        "    m.alpha = 0.02\n",
    );

    let preview = scan_delete_references(src, "film", None, &["film_edge".to_string()]);
    assert_eq!(preview.handle_var.as_deref(), Some("film"));
    assert_eq!(preview.owned_statement_spans.len(), 3);
    assert!(!preview.safe_to_delete_without_cascade);
    assert!(!preview.can_cascade_delete_cleanly);

    let all_ten = [
        DeleteReferenceSurface::Couplings,
        DeleteReferenceSurface::Drives,
        DeleteReferenceSurface::Monitors,
        DeleteReferenceSurface::FrozenSpins,
        DeleteReferenceSurface::TransportAndSpin,
        DeleteReferenceSurface::AntennasAndLeads,
        DeleteReferenceSurface::PerMagnetMeshOrFdm,
        DeleteReferenceSurface::BoundariesAndMechanics,
        DeleteReferenceSurface::RegionsAndHandleRefs,
        DeleteReferenceSurface::LoopsAndHelpers,
    ];
    for surface in all_ten {
        assert!(
            preview.impacted_surfaces.contains(&surface),
            "missing delete surface {surface:?}; got: {:?}",
            preview.impacted_surfaces
        );
    }

    // Without confirmation, DeleteEntity is blocked and returns the preview.
    let blocked = compute_surgical_patch(
        src,
        &[ScenePatchOp::DeleteEntity {
            entity_id: "film".into(),
            handle_var: None,
            region_ids: vec!["film_edge".into()],
            confirmed_cascade: false,
        }],
        &[],
        PatchMode::Preview,
        &[],
        &NoopFragmentProvider,
    );
    assert_eq!(blocked.applied_ops, 0);
    assert_eq!(blocked.unpatchable.len(), 1);
    assert!(blocked.delete_preview.is_some());
    assert_eq!(blocked.patched_source.as_deref(), Some(src));

    // Even WITH `confirmed_cascade: true`, unresolved loop reference `for m in (film,):`
    // MUST block deletion as `Unpatchable` rather than leaving a dangling NameError!
    let blocked_dangling = compute_surgical_patch(
        src,
        &[ScenePatchOp::DeleteEntity {
            entity_id: "film".into(),
            handle_var: None,
            region_ids: vec!["film_edge".into()],
            confirmed_cascade: true,
        }],
        &[],
        PatchMode::RebaseCheck,
        &[],
        &NoopFragmentProvider,
    );
    assert_eq!(blocked_dangling.applied_ops, 0);
    assert_eq!(blocked_dangling.unpatchable.len(), 1);
    assert!(!blocked_dangling.rebase_safe);
    assert_eq!(blocked_dangling.patched_source.as_deref(), Some(src));

    // When all cross-references are auto-removable declarative DSL statements,
    // `confirmed_cascade: true` executes the FULL delete plan (owned + cascade refs) with zero dangling refs!
    let cascade_src = concat!(
        "import fullmag as fm\n",
        "study = fm.study(\"cascade\")\n",
        "film = study.geometry(fm.Box(1e-7, 1e-7, 1e-8), name=\"film\")\n",
        "film.Ms = 800e3\n",
        "other = study.geometry(fm.Box(1e-7, 1e-7, 1e-8), name=\"other\")\n",
        "study.add_rkky_coupling(\"film\", \"other\", J=-1e-3)\n",
        "study.add_field_drive(target=\"film\", amplitude=1e-3)\n",
        "study.add_planar_monitor(target=fm.FieldTarget.object(\"film\"))\n",
        "study.absorbing_boundary(target=\"film\")\n",
    );
    let confirmed = compute_surgical_patch(
        cascade_src,
        &[ScenePatchOp::DeleteEntity {
            entity_id: "film".into(),
            handle_var: None,
            region_ids: vec![],
            confirmed_cascade: true,
        }],
        &[],
        PatchMode::RebaseCheck,
        &[],
        &NoopFragmentProvider,
    );
    assert!(confirmed.rebase_safe, "{:?}", confirmed.rebase_conflicts);
    assert!(
        confirmed
            .delete_preview
            .as_ref()
            .unwrap()
            .can_cascade_delete_cleanly
    );
    let patched = confirmed.patched_source.unwrap();
    assert!(!patched.contains("film"), "no dangling reference to `film` may remain:\n{patched}");
    assert!(patched.contains("other = study.geometry("));

    // Clean entity with zero references + `;` shared line + DefBuild owned statements.
    let clean_src = concat!(
        "import fullmag as fm\n",
        "study = fm.study(\"clean\")\n",
        "spare = study.geometry(fm.Box(1e-8, 1e-8, 1e-8), name=\"spare\")\n",
        "keep_x = 1; spare.alpha = 0.01\n",
        "spare.Ms = 800e3; keep_y = 2\n",
    );
    let clean_res = compute_surgical_patch(
        clean_src,
        &[ScenePatchOp::DeleteEntity {
            entity_id: "spare".into(),
            handle_var: None,
            region_ids: vec![],
            confirmed_cascade: false,
        }],
        &[],
        PatchMode::RebaseCheck,
        &[],
        &NoopFragmentProvider,
    );
    assert!(clean_res.rebase_safe, "{:?}", clean_res.rebase_conflicts);
    assert!(
        clean_res
            .delete_preview
            .as_ref()
            .unwrap()
            .safe_to_delete_without_cascade
    );
    let clean_patched = clean_res.patched_source.unwrap();
    assert!(!clean_patched.contains("spare"));
    assert!(clean_patched.contains("keep_x = 1\n"), "got:\n{clean_patched}");
    assert!(clean_patched.contains("keep_y = 2\n"), "got:\n{clean_patched}");

    // DefBuild entity deletion inside `def build():`.
    let def_build_src = concat!(
        "import fullmag as fm\n",
        "def build():\n",
        "    unused = fm.Box(size=(1e-7, 1e-7, 1e-8), name=\"unused\")\n",
        "    return fm.Problem(name=\"p\", magnets=[])\n",
    );
    let def_preview = scan_delete_references(def_build_src, "unused", Some("unused"), &[]);
    assert_eq!(def_preview.owned_statement_spans.len(), 1);
    assert!(def_preview.safe_to_delete_without_cascade);
}

#[test]
fn rebase_check_disjoint_overlap_syntax_error_and_apply_text_edits_validation() {
    let src = concat!(
        "import fullmag as fm\n",
        "study = fm.study(\"rb\")\n",
        "film = study.geometry(fm.Box(1e-7, 1e-7, 1e-8), name=\"film\")\n",
        "film.Ms = 800e3\n",
        "film.alpha = 0.01\n",
    );
    let analysis = analyze_script(src, None, &DslSchema::default(), None);
    let ms_pos = src.find("800e3").unwrap();
    let alpha_pos = src.find("0.01").unwrap();

    let op = vec![ScenePatchOp::UpdateValue {
        scope: "base".into(),
        entity_id: Some("film".into()),
        field_path: "Ms".into(),
        value: json!(900_000.0),
        const_strategy: ConstEditStrategy::Protect,
        force_override: false,
    }];

    // 1. Disjoint user edit on `film.alpha` -> rebase_safe == true.
    let ok = compute_surgical_patch(
        src,
        &op,
        &analysis.bindings,
        PatchMode::RebaseCheck,
        &[ByteRange::new(alpha_pos, alpha_pos + 4)],
        &NoopFragmentProvider,
    );
    assert!(ok.rebase_safe);
    assert!(ok.rebase_conflicts.is_empty());

    // 2. Overlapping user edit on `800e3` -> rebase_safe == false.
    let collide = compute_surgical_patch(
        src,
        &op,
        &analysis.bindings,
        PatchMode::RebaseCheck,
        &[ByteRange::new(ms_pos, ms_pos + 5)],
        &NoopFragmentProvider,
    );
    assert!(!collide.rebase_safe);
    assert_eq!(collide.rebase_conflicts.len(), 1);

    // 3. Pre-existing syntax error -> rebase_safe == false.
    let broken = format!("{src}study.stages.add_run(duration=\n");
    let broken_analysis = analyze_script(&broken, None, &DslSchema::default(), None);
    assert!(broken_analysis.has_syntax_errors);
    let broken_res = compute_surgical_patch(
        &broken,
        &op,
        &broken_analysis.bindings,
        PatchMode::RebaseCheck,
        &[],
        &NoopFragmentProvider,
    );
    assert!(!broken_res.rebase_safe);
    assert!(!broken_res.rebase_conflicts.is_empty());

    // 4. `apply_text_edits` fail-closed checks: out-of-bounds, non-UTF-8 boundary, overlap.
    assert!(apply_text_edits("abc", &[TextEdit::new(0, 10, "x")]).is_err());
    assert!(apply_text_edits("αβ", &[TextEdit::new(1, 2, "x")]).is_err());
    assert!(apply_text_edits("abcdef", &[TextEdit::new(1, 4, "x"), TextEdit::new(3, 5, "y")]).is_err());
    assert_eq!(
        apply_text_edits("abcdef", &[TextEdit::new(4, 6, "Z"), TextEdit::new(0, 2, "A")]).unwrap(),
        "AcdZ"
    );
}

#[test]
fn corpus_regression_all_five_examples() {
    let schema = task4_schema();

    // 1. `examples/permalloy_layer_cofeb_rings_relax_300nm.py`
    {
        let src = load_example("permalloy_layer_cofeb_rings_relax_300nm.py");
        let analysis = analyze_script(&src, None, &schema, None);
        assert!(!analysis.has_syntax_errors);

        // Patch `layer.mesh(maximum_element_size=20 * NM)` -> `25 * NM` surgically.
        let res = compute_surgical_patch_with_schema(
            &src,
            &[ScenePatchOp::UpdateValue {
                scope: "base".into(),
                entity_id: Some("permalloy_layer".into()),
                field_path: "mesh.maximum_element_size".into(),
                value: json!(25e-9),
                const_strategy: ConstEditStrategy::Protect,
                force_override: false,
            }],
            &analysis.bindings,
            PatchMode::RebaseCheck,
            &[],
            &NoopFragmentProvider,
            &schema,
        );
        assert!(res.unpatchable.is_empty(), "{:?}", res.unpatchable);
        assert!(res.rebase_safe);
        assert_eq!(res.edits.len(), 1);
        let patched = res.patched_source.unwrap();
        assert!(patched.contains("maximum_element_size=25 * NM,"));
        // Byte-exact preservation of everything except `20` -> `25`.
        assert_eq!(patched.replacen("maximum_element_size=25 * NM,", "maximum_element_size=20 * NM,", 1), src);

        // Loop-generated `ring.Ms = 1.51e6` is protected by Option A.
        let loop_binding = analysis
            .bindings
            .iter()
            .find(|b| b.field_path == "Ms" && b.entity_id.is_none())
            .expect("expected loop ring.Ms binding");
        assert_eq!(loop_binding.editability, EditabilityClass::LoopGenerated);

        // Safe delete of `cofeb_top_ring` flags `LoopsAndHelpers` due to `for ring in (top_ring,):`.
        let del = scan_delete_references(&src, "cofeb_top_ring", None, &[]);
        assert!(!del.safe_to_delete_without_cascade);
        assert!(del.impacted_surfaces.contains(&DeleteReferenceSurface::LoopsAndHelpers));

        // Geometry anchor lands before `study.build_domain_mesh()`.
        let anchor =
            resolve_insertion_anchor(&src, "geometry_materials", analysis.surface, &analysis.style);
        assert_eq!(anchor.kind, AnchorKind::BeforeBuildDomainMesh);
    }

    // 2. `examples/arch_skyrmion_relax_50nm.py`
    {
        let src = load_example("arch_skyrmion_relax_50nm.py");
        let analysis = analyze_script(&src, None, &schema, None);
        assert!(!analysis.has_syntax_errors);

        // `waveguide.mesh.size_field(core_relaxation["kind"], **core_relaxation["params"])` blocks kwarg injection.
        let sf_binding = analysis
            .bindings
            .iter()
            .find(|b| b.field_path == "size_field.**kwargs")
            .expect("expected size_field.**kwargs binding");
        let sf_res = compute_surgical_patch_with_schema(
            &src,
            &[ScenePatchOp::SetKwarg {
                scope: sf_binding.scope.clone(),
                entity_id: sf_binding.entity_id.clone(),
                field_path: sf_binding.field_path.clone(),
                param_name: "maximum_element_size".into(),
                value: json!(4e-9),
                switch_alias: false,
                const_strategy: ConstEditStrategy::Protect,
                force_override: false,
            }],
            &analysis.bindings,
            PatchMode::Preview,
            &[],
            &NoopFragmentProvider,
            &schema,
        );
        assert_eq!(sf_res.applied_ops, 0);
        assert_eq!(sf_res.unpatchable[0].editability, EditabilityClass::UnpackedKwargs);

        // `waveguide.Ms = MS`: EditDefinition updates `MS = 956e3` -> `MS = 1050e3` cleanly.
        let ms_res = compute_surgical_patch_with_schema(
            &src,
            &[ScenePatchOp::UpdateValue {
                scope: "base".into(),
                entity_id: Some("arch_waveguide".into()),
                field_path: "Ms".into(),
                value: json!(1_050_000.0),
                const_strategy: ConstEditStrategy::EditDefinition,
                force_override: false,
            }],
            &analysis.bindings,
            PatchMode::RebaseCheck,
            &[],
            &NoopFragmentProvider,
            &schema,
        );
        assert!(ms_res.rebase_safe);
        let patched = ms_res.patched_source.unwrap();
        assert!(patched.contains("MS = 1050e3\n"));
        assert!(patched.contains("waveguide.Ms = MS\n"));

        // `SKYRMION_RADIUS` is protected as `EnvRead`.
        let sky_line = find_line_number(&src, "radius=SKYRMION_RADIUS");
        let trace = vec![RuntimeCallSite {
            scope: "base".into(),
            entity_id: Some("arch_waveguide".into()),
            field_path: "m.radius".into(),
            file: "arch_skyrmion_relax_50nm.py".into(),
            f_lineno: sky_line - 1, // `fm.texture.neel_skyrmion(` starts one line above
            callee_name: "neel_skyrmion".into(),
            line_ordinal: 0,
            stack_class: RuntimeStackClass::DirectModule,
            user_stack: vec![],
            evaluated_value: Some(json!(120e-9)),
        }];
        let joined = join_provenance(&src, &schema, &trace);
        assert_eq!(joined[0].editability, EditabilityClass::EnvRead);
    }

    // 3. `examples/stno_vortex_mtj_workflow.py`
    {
        let src = load_example("stno_vortex_mtj_workflow.py");
        let analysis = analyze_script(&src, None, &schema, None);
        assert!(!analysis.has_syntax_errors);

        // `universe_mesh["maximum_element_size"]` is protected as `DictLookup`.
        let dict_b = analysis
            .bindings
            .iter()
            .find(|b| b.field_path == "mesh.maximum_element_size" && b.entity_id.is_none())
            .expect("expected universe.mesh maximum_element_size binding");
        assert_eq!(dict_b.editability, EditabilityClass::DictLookup);

        // `body.Ms = 700000` patches cleanly to `850000` preserving every other byte.
        let ms_res = compute_surgical_patch_with_schema(
            &src,
            &[ScenePatchOp::UpdateValue {
                scope: "base".into(),
                entity_id: Some("free".into()),
                field_path: "Ms".into(),
                value: json!(850_000),
                const_strategy: ConstEditStrategy::Protect,
                force_override: false,
            }],
            &analysis.bindings,
            PatchMode::RebaseCheck,
            &[],
            &NoopFragmentProvider,
            &schema,
        );
        assert!(ms_res.rebase_safe);
        let patched = ms_res.patched_source.unwrap();
        assert!(patched.contains("body.Ms = 850000\n"));
        assert_eq!(patched.replacen("body.Ms = 850000\n", "body.Ms = 700000\n", 1), src);
    }

    // 4. `examples/fem_antenna_sushruth_2020_gsg.py`
    {
        let src = load_example("fem_antenna_sushruth_2020_gsg.py");
        let analysis = analyze_script(&src, None, &schema, None);
        assert!(!analysis.has_syntax_errors);

        let ant_del = scan_delete_references(&src, "antenna", None, &[]);
        assert!(!ant_del.safe_to_delete_without_cascade);
        assert_eq!(ant_del.owned_statement_spans.len(), 1);
        for expected in [
            DeleteReferenceSurface::AntennasAndLeads,
            DeleteReferenceSurface::TransportAndSpin,
            DeleteReferenceSurface::LoopsAndHelpers,
            DeleteReferenceSurface::RegionsAndHandleRefs,
            DeleteReferenceSurface::BoundariesAndMechanics,
        ] {
            assert!(
                ant_del.impacted_surfaces.contains(&expected),
                "missing surface {expected:?} for antenna; got {:?}",
                ant_del.impacted_surfaces
            );
        }

        let samp_del = scan_delete_references(&src, "sampling", None, &[]);
        assert!(!samp_del.safe_to_delete_without_cascade);
        assert!(samp_del.impacted_surfaces.contains(&DeleteReferenceSurface::Monitors));

        // Geometry insertion anchor respects `# %% Raw inspection fields only...` cell boundary.
        let anchor = resolve_insertion_anchor(
            &src,
            "geometry_materials",
            analysis.surface,
            &analysis.style,
        );
        assert_eq!(anchor.kind, AnchorKind::BeforeFirstStage);
        let stage_cell = src.find("# %% Raw inspection fields only").unwrap();
        assert_eq!(anchor.byte_offset, stage_cell);
    }

    // 5. `examples/exchange_relax.py`
    {
        let src = load_example("exchange_relax.py");
        let analysis = analyze_script(&src, None, &schema, None);
        assert!(!analysis.has_syntax_errors);
        assert_eq!(analysis.surface, ScriptSurface::DefBuild);

        // In-place scalar update succeeds cleanly while preserving underscore int grouping.
        let upd_res = compute_surgical_patch_with_schema(
            &src,
            &[ScenePatchOp::UpdateValue {
                scope: "base".into(),
                entity_id: None,
                field_path: "Relaxation.max_steps".into(),
                value: json!(75_000),
                const_strategy: ConstEditStrategy::Protect,
                force_override: false,
            }],
            &analysis.bindings,
            PatchMode::RebaseCheck,
            &[],
            &NoopFragmentProvider,
            &schema,
        );
        assert!(upd_res.unpatchable.is_empty(), "{:?}", upd_res.unpatchable);
        assert!(upd_res.rebase_safe, "{:?}", upd_res.rebase_conflicts);
        let patched = upd_res.patched_source.unwrap();
        assert!(
            patched.contains("max_steps=75_000,"),
            "underscore grouping must survive:\n{patched}"
        );

        // InsertEntity on explicit `return fm.Problem(magnets=[magnet], ...)` without StudyBuilder
        // MUST fail closed as Unpatchable rather than emitting a dead unattached local variable!
        let ins_res = compute_surgical_patch_with_schema(
            &src,
            &[ScenePatchOp::InsertEntity {
                domain: "geometry_materials".into(),
                payload: json!({ "name": "spacer" }),
            }],
            &analysis.bindings,
            PatchMode::Preview,
            &[],
            &MockFragmentProvider,
            &schema,
        );
        assert_eq!(ins_res.applied_ops, 0);
        assert_eq!(ins_res.unpatchable.len(), 1);
    }
}

#[test]
fn task4_fix_round_1_regressions() {
    // 1. Critical #2: Two owned statements on the SAME `;` line must merge cleanly without
    // overlapping TextEdits, consume the full line when all statements on the line are owned,
    // and preserve unowned neighbors cleanly in all `;` permutations.
    let semi_src = concat!(
        "import fullmag as fm\n",
        "study = fm.study(\"semi\")\n",
        "spare = study.geometry(fm.Box(1e-8, 1e-8, 1e-8), name=\"spare\")\n",
        "spare.Ms = 800e3; spare.alpha = 0.01\n",
        "spare.Aex = 13e-12; spare.Ku1 = 1e4; keep_z = 3\n",
        "spare.Dind = 1e-3; keep_mid = 1; spare.Dbulk = 2e-3\n",
        "keep_tail = 4\n",
    );
    let semi_res = compute_surgical_patch(
        semi_src,
        &[ScenePatchOp::DeleteEntity {
            entity_id: "spare".into(),
            handle_var: None,
            region_ids: vec![],
            confirmed_cascade: false,
        }],
        &[],
        PatchMode::RebaseCheck,
        &[],
        &NoopFragmentProvider,
    );
    assert!(
        semi_res.unpatchable.is_empty(),
        "unexpected unpatchable: {:?}",
        semi_res.unpatchable
    );
    assert!(
        semi_res.rebase_safe,
        "semicolon owned statements must never overlap: {:?}",
        semi_res.rebase_conflicts
    );
    let semi_patched = semi_res.patched_source.expect("patched_source");
    assert!(!semi_patched.contains("spare"));
    assert!(
        !semi_patched.contains("\n\n"),
        "fully-owned `;` line must not leave stray blank line:\n{semi_patched}"
    );
    assert!(semi_patched.contains("\nkeep_z = 3\n"), "got:\n{semi_patched}");
    assert!(semi_patched.contains("\nkeep_mid = 1\n"), "got:\n{semi_patched}");
    assert!(semi_patched.contains("\nkeep_tail = 4\n"), "got:\n{semi_patched}");

    // 2. Important #3: Real Fullmag `.freeze_spins(...)` DSL calls on region handles surface FrozenSpins.
    let freeze_src = concat!(
        "import fullmag as fm\n",
        "study = fm.study(\"freeze\")\n",
        "film = study.geometry(fm.Box(1e-7, 1e-7, 1e-8), name=\"film\")\n",
        "edge = film.add_region(\"edge\", fm.Box(1e-8, 1e-7, 1e-8))\n",
        "edge.freeze_spins(enabled=True)\n",
    );
    let freeze_preview = scan_delete_references(freeze_src, "film", None, &["edge".to_string()]);
    assert!(!freeze_preview.safe_to_delete_without_cascade);
    assert!(
        freeze_preview
            .impacted_surfaces
            .contains(&DeleteReferenceSurface::FrozenSpins),
        "expected FrozenSpins from .freeze_spins(...), got {:?}",
        freeze_preview.impacted_surfaces
    );
    assert!(
        freeze_preview
            .references
            .iter()
            .any(|h| h.surface == DeleteReferenceSurface::FrozenSpins && h.snippet.contains("edge.freeze_spins")),
        "expected hit specifically on edge.freeze_spins, got {:?}",
        freeze_preview.references
    );

    // 3. Important #4: `RemoveKwarg` enforces Option-A guards (loop/branch/helper & protected values).
    let rem_guard_src = concat!(
        "import os\n",
        "import fullmag as fm\n",
        "ADAPTIVE_DT = float(os.environ.get(\"DT\", \"1e-13\"))\n",
        "study = fm.study(\"rem_guard\")\n",
        "study.stages.add_run(until=2e-9, dt=ADAPTIVE_DT)\n",
        "for _ in range(2):\n",
        "    study.stages.add_relax(algorithm=\"llg_overdamped\", max_steps=100)\n",
        "if True:\n",
        "    study.stages.add_minimize(method=\"bb\", max_steps=50)\n",
    );
    let rem_guard_analysis = analyze_script(rem_guard_src, None, &DslSchema::default(), None);
    let rem_guard_res = compute_surgical_patch(
        rem_guard_src,
        &[
            ScenePatchOp::RemoveKwarg {
                scope: "stage:0".into(),
                entity_id: None,
                field_path: "add_run.until".into(),
                param_name: "dt".into(),
            },
            ScenePatchOp::RemoveKwarg {
                scope: "stage:1".into(),
                entity_id: None,
                field_path: "add_relax.algorithm".into(),
                param_name: "max_steps".into(),
            },
            ScenePatchOp::RemoveKwarg {
                scope: "stage:2".into(),
                entity_id: None,
                field_path: "add_minimize.method".into(),
                param_name: "max_steps".into(),
            },
        ],
        &rem_guard_analysis.bindings,
        PatchMode::Preview,
        &[],
        &NoopFragmentProvider,
    );
    assert_eq!(rem_guard_res.applied_ops, 0);
    assert_eq!(rem_guard_res.unpatchable.len(), 3);
    assert_eq!(rem_guard_res.unpatchable[0].editability, EditabilityClass::EnvRead);
    assert_eq!(rem_guard_res.unpatchable[1].editability, EditabilityClass::LoopGenerated);
    assert_eq!(rem_guard_res.unpatchable[2].editability, EditabilityClass::BranchBound);
    assert_eq!(rem_guard_res.patched_source.as_deref(), Some(rem_guard_src));

    // 4. Important #5: Multiline `.translate()` unwrap keeps required outer parens on assignments.
    let multi_tr_src = concat!(
        "import fullmag as fm\n",
        "NM = 1e-9\n",
        "outer = fm.Cylinder(radius=150 * NM, height=50 * NM)\n",
        "inner = fm.Cylinder(radius=50 * NM, height=50 * NM)\n",
        "ring = (\n",
        "    outer\n",
        "    - inner\n",
        ").translate((0.0, 0.0, 100 * NM))\n",
    );
    let expr_start = multi_tr_src.find("(\n    outer").unwrap();
    let expr_end = multi_tr_src.len() - 1; // exclude final `\n`
    let multi_tr_binding = vec![ScriptEntityBinding {
        scope: "base".into(),
        entity_id: Some("ring".into()),
        field_path: "geometry.translation".into(),
        span: ByteRange::new(expr_start, expr_end),
        value_span: ByteRange::new(expr_start, expr_end),
        editability: EditabilityClass::UnitScaledLiteral {
            factor_symbol: "NM".into(),
            scale_si: 1e-9,
        },
        evaluated_value: None,
        runtime_trace_index: None,
    }];
    let multi_tr_res = compute_surgical_patch(
        multi_tr_src,
        &[ScenePatchOp::SetTranslation {
            scope: "base".into(),
            entity_id: Some("ring".into()),
            field_path: "geometry.translation".into(),
            translation_m: [0.0, 0.0, 0.0],
        }],
        &multi_tr_binding,
        PatchMode::RebaseCheck,
        &[],
        &NoopFragmentProvider,
    );
    assert!(
        multi_tr_res.rebase_safe,
        "multiline unwrap must remain valid Python: {:?}",
        multi_tr_res.rebase_conflicts
    );
    let multi_tr_patched = multi_tr_res.patched_source.unwrap();
    assert!(
        multi_tr_patched.contains("ring = (\n    outer\n    - inner\n)\n"),
        "outer parens must be kept for multiline binary assignment:\n{multi_tr_patched}"
    );

    // 5. Minor #6: Unary `+` wrapping `(20 * NM)` preserves `* NM` and flips cleanly to `-`.
    let unary_plus_src = concat!(
        "import fullmag as fm\n",
        "NM = 1e-9\n",
        "study = fm.study(\"plus\")\n",
        "film = study.geometry(fm.Box(1e-7, 1e-7, 1e-8), name=\"film\")\n",
        "film.mesh(maximum_element_size=+(20 * NM))\n",
    );
    let plus_analysis = analyze_script(unary_plus_src, None, &DslSchema::default(), None);
    let plus_pos = compute_surgical_patch(
        unary_plus_src,
        &[ScenePatchOp::UpdateValue {
            scope: "base".into(),
            entity_id: Some("film".into()),
            field_path: "mesh.maximum_element_size".into(),
            value: json!(25e-9),
            const_strategy: ConstEditStrategy::Protect,
            force_override: false,
        }],
        &plus_analysis.bindings,
        PatchMode::RebaseCheck,
        &[],
        &NoopFragmentProvider,
    );
    assert!(plus_pos.rebase_safe);
    assert!(
        plus_pos
            .patched_source
            .as_deref()
            .unwrap()
            .contains("maximum_element_size=+(25 * NM)"),
        "got: {:?}",
        plus_pos.patched_source
    );

    let plus_neg = compute_surgical_patch(
        unary_plus_src,
        &[ScenePatchOp::UpdateValue {
            scope: "base".into(),
            entity_id: Some("film".into()),
            field_path: "mesh.maximum_element_size".into(),
            value: json!(-25e-9),
            const_strategy: ConstEditStrategy::Protect,
            force_override: false,
        }],
        &plus_analysis.bindings,
        PatchMode::RebaseCheck,
        &[],
        &NoopFragmentProvider,
    );
    assert!(plus_neg.rebase_safe);
    assert!(
        plus_neg
            .patched_source
            .as_deref()
            .unwrap()
            .contains("maximum_element_size=-(25 * NM)"),
        "got: {:?}",
        plus_neg.patched_source
    );

    // 6. Minor #7: Handle variable referenced inside an f-string interpolation (`f"{film}_out"`) is scanned.
    let fstr_src = concat!(
        "import fullmag as fm\n",
        "study = fm.study(\"fstr\")\n",
        "film = study.geometry(fm.Box(1e-7, 1e-7, 1e-8), name=\"film\")\n",
        "label = f\"{film}_out\"\n",
    );
    let fstr_preview = scan_delete_references(fstr_src, "film", None, &[]);
    assert!(!fstr_preview.safe_to_delete_without_cascade);
    assert!(
        fstr_preview
            .references
            .iter()
            .any(|h| h.matched_token == "film" && h.snippet.contains("label = f\"{film}_out\"")),
        "expected f-string interpolation hit, got {:?}",
        fstr_preview.references
    );
}

#[test]
fn external_audit_remediation_all_ten_findings() {
    let schema = task4_schema();

    // ── Finding 1 (Critical #1): Rebase MUST reject field/entity/editability drift ──
    {
        let s0 = concat!(
            "import fullmag as fm\n",
            "KVAL = 50e3\n",
            "study = fm.study(\"drift\")\n",
            "film = study.geometry(fm.Box(1e-7, 1e-7, 1e-8), name=\"film\")\n",
            "pad2 = study.geometry(fm.Box(1e-7, 1e-7, 1e-8), name=\"pad2\")\n",
            "film.Ku1 = 50e3\n",
        );
        let stale = analyze_script(s0, None, &schema, None).bindings;
        let ku_op = vec![ScenePatchOp::UpdateValue {
            scope: "base".into(),
            entity_id: Some("film".into()),
            field_path: "Ku1".into(),
            value: json!(80_000.0),
            const_strategy: ConstEditStrategy::Protect,
            force_override: false,
        }];

        // 1a. Manual rename `film.Ku1 = 50e3` -> `film.Kc1 = 50e3` (disjoint from `50e3` value span!).
        let s_attr_drift = s0.replace("film.Ku1", "film.Kc1");
        let attr_pos = s_attr_drift.find("Kc1").unwrap();
        let res_attr = compute_surgical_patch_with_schema(
            &s_attr_drift,
            &ku_op,
            &stale,
            PatchMode::RebaseCheck,
            &[ByteRange::new(attr_pos, attr_pos + 3)],
            &NoopFragmentProvider,
            &schema,
        );
        assert!(!res_attr.rebase_safe, "renaming Ku1 -> Kc1 MUST fail rebase_check");
        assert!(!res_attr.rebase_conflicts.is_empty());
        assert_eq!(res_attr.applied_ops, 0);
        assert_eq!(res_attr.patched_source.as_deref(), Some(s_attr_drift.as_str()));

        // 1b. Manual entity handle swap `film.Ku1 = 50e3` -> `pad2.Ku1 = 50e3` (same length).
        let s_ent_drift = s0.replace("film.Ku1", "pad2.Ku1");
        let res_ent = compute_surgical_patch_with_schema(
            &s_ent_drift,
            &ku_op,
            &stale,
            PatchMode::RebaseCheck,
            &[],
            &NoopFragmentProvider,
            &schema,
        );
        assert!(!res_ent.rebase_safe, "swapping film -> pad2 MUST fail rebase_check");
        assert_eq!(res_ent.applied_ops, 0);
        assert_eq!(res_ent.patched_source.as_deref(), Some(s_ent_drift.as_str()));

        // 1c. Manual editability drift `film.Ku1 = 50e3` -> `film.Ku1 = KVAL` (same length).
        let s_edit_drift = s0.replace("film.Ku1 = 50e3", "film.Ku1 = KVAL");
        let res_edit = compute_surgical_patch_with_schema(
            &s_edit_drift,
            &ku_op,
            &stale,
            PatchMode::RebaseCheck,
            &[],
            &NoopFragmentProvider,
            &schema,
        );
        assert!(!res_edit.rebase_safe, "changing literal -> const MUST fail rebase_check");
        assert_eq!(res_edit.applied_ops, 0);
    }

    // ── Finding 2 (Critical #2): Sequential handle reassignment timeline `m = study.geometry(...)` ──
    {
        let seq_src = concat!(
            "import fullmag as fm\n",
            "study = fm.study(\"seq\")\n",
            "m = study.geometry(fm.Box(1e-7, 1e-7, 1e-8), name=\"layer_a\")\n",
            "m.Ms = 800e3\n",
            "m.alpha = 0.01\n",
            "m = study.geometry(fm.Box(2e-7, 2e-7, 2e-8), name=\"layer_b\")\n",
            "m.Ms = 1.6e6\n",
            "m.alpha = 0.02\n",
        );

        // Analysis must resolve each `m.Ms` to the entity active at that byte offset.
        let seq_analysis = analyze_script(seq_src, None, &schema, None);
        let ms_a = seq_analysis
            .bindings
            .iter()
            .find(|b| b.entity_id.as_deref() == Some("layer_a") && b.field_path == "Ms")
            .expect("layer_a Ms binding");
        assert_eq!(ms_a.value_span.slice(seq_src), Some("800e3"));
        let ms_b = seq_analysis
            .bindings
            .iter()
            .find(|b| b.entity_id.as_deref() == Some("layer_b") && b.field_path == "Ms")
            .expect("layer_b Ms binding");
        assert_eq!(ms_b.value_span.slice(seq_src), Some("1.6e6"));

        // Deleting `layer_a` deletes ONLY layer_a's declaration & properties, preserving layer_b!
        let del_a = compute_surgical_patch(
            seq_src,
            &[ScenePatchOp::DeleteEntity {
                entity_id: "layer_a".into(),
                handle_var: None,
                region_ids: vec![],
                confirmed_cascade: false,
            }],
            &[],
            PatchMode::RebaseCheck,
            &[],
            &NoopFragmentProvider,
        );
        assert!(del_a.rebase_safe, "{:?}", del_a.rebase_conflicts);
        let patched_a = del_a.patched_source.unwrap();
        assert!(!patched_a.contains("layer_a"));
        assert!(!patched_a.contains("800e3"));
        assert!(patched_a.contains("name=\"layer_b\""));
        assert!(patched_a.contains("m.Ms = 1.6e6"));

        // Deleting `layer_b` deletes ONLY layer_b's declaration & properties, preserving layer_a!
        let del_b = compute_surgical_patch(
            seq_src,
            &[ScenePatchOp::DeleteEntity {
                entity_id: "layer_b".into(),
                handle_var: None,
                region_ids: vec![],
                confirmed_cascade: false,
            }],
            &[],
            PatchMode::RebaseCheck,
            &[],
            &NoopFragmentProvider,
        );
        assert!(del_b.rebase_safe, "{:?}", del_b.rebase_conflicts);
        let patched_b = del_b.patched_source.unwrap();
        assert!(!patched_b.contains("layer_b"));
        assert!(!patched_b.contains("1.6e6"));
        assert!(patched_b.contains("name=\"layer_a\""));
        assert!(patched_b.contains("m.Ms = 800e3"));
    }

    // ── Finding 3 (Critical #3): `tolT` [T] <-> `tolA` [A/m] unit conversion via `MU0_SI` ──
    {
        // 3a. Existing `tolA=...` updated by `tolT` with `switch_alias: false` -> converts `tolT / MU0_SI`.
        let src_a = concat!(
            "import fullmag as fm\n",
            "study = fm.study(\"tol_a\")\n",
            "study.stages.add_relax(algorithm=\"llg_overdamped\", tolA=1e-4)\n",
        );
        let an_a = analyze_script(src_a, None, &schema, None);
        let res_t_to_a = compute_surgical_patch_with_schema(
            src_a,
            &[ScenePatchOp::SetKwarg {
                scope: "stage:0".into(),
                entity_id: None,
                field_path: "stages.algorithm".into(),
                param_name: "tolT".into(),
                value: json!(100.0 * MU0_SI),
                switch_alias: false,
                const_strategy: ConstEditStrategy::Protect,
                force_override: false,
            }],
            &an_a.bindings,
            PatchMode::RebaseCheck,
            &[],
            &NoopFragmentProvider,
            &schema,
        );
        assert!(res_t_to_a.rebase_safe);
        let patched_a = res_t_to_a.patched_source.unwrap();
        let parsed_a = analyze_script(&patched_a, None, &schema, None);
        let relax_a = parsed_a
            .commands
            .iter()
            .find(|c| c.callee == "study.stages.add_relax")
            .unwrap();
        let tola_arg = relax_a
            .args
            .iter()
            .find(|a| a.name.as_deref() == Some("tolA"))
            .expect("tolA must be preserved when switch_alias=false");
        let val_a = tola_arg.evaluated_value.as_ref().unwrap().as_f64().unwrap();
        assert!(
            (val_a - 100.0).abs() < 1e-6,
            "expected tolA ~= 100.0 A/m, got {val_a} in:\n{patched_a}"
        );

        // 3b. Existing `tolT=...` updated by `tolA` with `switch_alias: false` -> converts `tolA * MU0_SI`.
        let src_t = concat!(
            "import fullmag as fm\n",
            "study = fm.study(\"tol_t\")\n",
            "study.stages.add_relax(algorithm=\"llg_overdamped\", tolT=1e-4)\n",
        );
        let an_t = analyze_script(src_t, None, &schema, None);
        let res_a_to_t = compute_surgical_patch_with_schema(
            src_t,
            &[ScenePatchOp::SetKwarg {
                scope: "stage:0".into(),
                entity_id: None,
                field_path: "stages.algorithm".into(),
                param_name: "tolA".into(),
                value: json!(100.0),
                switch_alias: false,
                const_strategy: ConstEditStrategy::Protect,
                force_override: false,
            }],
            &an_t.bindings,
            PatchMode::RebaseCheck,
            &[],
            &NoopFragmentProvider,
            &schema,
        );
        assert!(res_a_to_t.rebase_safe);
        let patched_t = res_a_to_t.patched_source.unwrap();
        let parsed_t = analyze_script(&patched_t, None, &schema, None);
        let relax_t = parsed_t
            .commands
            .iter()
            .find(|c| c.callee == "study.stages.add_relax")
            .unwrap();
        let tolt_arg = relax_t
            .args
            .iter()
            .find(|a| a.name.as_deref() == Some("tolT"))
            .expect("tolT must be preserved when switch_alias=false");
        let val_t = tolt_arg.evaluated_value.as_ref().unwrap().as_f64().unwrap();
        let expected_t = 100.0 * MU0_SI;
        assert!(
            (val_t - expected_t).abs() < 1e-10,
            "expected tolT ~= {expected_t} T, got {val_t} in:\n{patched_t}"
        );

        // 3c. Switching `tolT=0.1 * mT` -> `tolA=80.0` (`switch_alias: true`) drops `* mT`.
        let src_mt = concat!(
            "import fullmag as fm\n",
            "mT = 1e-3\n",
            "study = fm.study(\"tol_mt\")\n",
            "study.stages.add_relax(algorithm=\"llg_overdamped\", tolT=0.1 * mT)\n",
        );
        let an_mt = analyze_script(src_mt, None, &schema, None);
        let res_sw = compute_surgical_patch_with_schema(
            src_mt,
            &[ScenePatchOp::SetKwarg {
                scope: "stage:0".into(),
                entity_id: None,
                field_path: "stages.algorithm".into(),
                param_name: "tolA".into(),
                value: json!(80.0),
                switch_alias: true,
                const_strategy: ConstEditStrategy::Protect,
                force_override: false,
            }],
            &an_mt.bindings,
            PatchMode::RebaseCheck,
            &[],
            &NoopFragmentProvider,
            &schema,
        );
        assert!(res_sw.rebase_safe);
        let patched_sw = res_sw.patched_source.unwrap();
        assert!(
            patched_sw.contains("tolA=80)"),
            "switching tolT=0.1 * mT -> tolA must not retain * mT:\n{patched_sw}"
        );
        assert!(!patched_sw.contains("tolT"));
    }

    // ── Finding 5 (Important #1): `examples/fem_exchange_zeeman.py` & `def build()` with `fm.study()` ──
    {
        let zeeman_src = load_example("fem_exchange_zeeman.py");
        let z_an = analyze_script(&zeeman_src, None, &schema, None);
        assert!(!z_an.has_syntax_errors);
        assert_eq!(z_an.surface, ScriptSurface::DefBuild);

        // Scalar update in `def build()` succeeds, while InsertEntity fails closed as Unpatchable.
        let z_upd = compute_surgical_patch_with_schema(
            &zeeman_src,
            &[ScenePatchOp::UpdateValue {
                scope: "base".into(),
                entity_id: None,
                field_path: "Material.Ms".into(),
                value: json!(950_000.0),
                const_strategy: ConstEditStrategy::Protect,
                force_override: false,
            }],
            &z_an.bindings,
            PatchMode::RebaseCheck,
            &[],
            &NoopFragmentProvider,
            &schema,
        );
        assert!(z_upd.rebase_safe, "{:?}", z_upd.rebase_conflicts);
        assert!(z_upd.patched_source.unwrap().contains("Ms=950e3"));

        let z_ins = compute_surgical_patch_with_schema(
            &zeeman_src,
            &[ScenePatchOp::InsertEntity {
                domain: "geometry_materials".into(),
                payload: json!({ "name": "extra" }),
            }],
            &z_an.bindings,
            PatchMode::Preview,
            &[],
            &MockFragmentProvider,
            &schema,
        );
        assert_eq!(z_ins.applied_ops, 0);
        assert_eq!(z_ins.unpatchable.len(), 1);

        // Local `study = fm.study(...)` inside `def build()` resolves `DefBuild` and anchors inside `def build()`.
        let build_study_src = concat!(
            "import fullmag as fm\n",
            "def build() -> fm.Problem:\n",
            "    study = fm.study(\"in_build\")\n",
            "    film = study.geometry(fm.Box(1e-7, 1e-7, 1e-8), name=\"film\")\n",
            "    study.build_domain_mesh()\n",
            "    return study.to_problem()\n",
        );
        let bs_an = analyze_script(build_study_src, None, &schema, None);
        assert_eq!(bs_an.surface, ScriptSurface::DefBuild);
        let bs_ins = compute_surgical_patch_with_schema(
            build_study_src,
            &[ScenePatchOp::InsertEntity {
                domain: "geometry_materials".into(),
                payload: json!({ "name": "cap" }),
            }],
            &bs_an.bindings,
            PatchMode::RebaseCheck,
            &[],
            &MockFragmentProvider,
            &schema,
        );
        assert!(bs_ins.rebase_safe, "{:?}", bs_ins.rebase_conflicts);
        let bs_patched = bs_ins.patched_source.unwrap();
        assert!(
            bs_patched.contains("    cap = study.geometry(")
                && bs_patched.find("    cap = study.geometry(").unwrap()
                    < bs_patched.find("    study.build_domain_mesh()").unwrap(),
            "entity must insert inside def build() before study.build_domain_mesh():\n{bs_patched}"
        );
    }

    // ── Finding 6 (Important #2): Provenance join `file`, strict `line_ordinal`, `stage_id=`, multi-stage scopes ──
    {
        let prov_src = concat!(
            "import fullmag as fm\n",
            "study = fm.study(\"prov\")\n",
            "study.save(\"m\", every=1e-12); study.save(\"E\", every=2e-12)\n",
            "s_a = study.stages.add_run(until=1e-9, stage_id=\"pulse_a\")\n",
            "study.stages.add_run(until=2e-9, stage_id=\"pulse_b\")\n",
            "study.stages.add_run(until=3e-9)\n",
            "study.stages.add_run(until=4e-9)\n",
        );

        let trace = vec![
            // Foreign module call site must yield `Unmapped` when target script path is supplied.
            RuntimeCallSite {
                scope: "base".into(),
                entity_id: None,
                field_path: "output.every".into(),
                file: "/proj/helpers/other.py".into(),
                f_lineno: 3,
                callee_name: "save".into(),
                line_ordinal: 0,
                stack_class: RuntimeStackClass::DirectModule,
                user_stack: vec![],
                evaluated_value: Some(json!(1e-12)),
            },
            // Same-file valid ordinal 1 maps to second `study.save`.
            RuntimeCallSite {
                scope: "base".into(),
                entity_id: None,
                field_path: "output.every".into(),
                file: "/proj/studies/prov.py".into(),
                f_lineno: 3,
                callee_name: "save".into(),
                line_ordinal: 1,
                stack_class: RuntimeStackClass::DirectModule,
                user_stack: vec![],
                evaluated_value: Some(json!(2e-12)),
            },
            // Out-of-range `line_ordinal: 5` MUST yield `Unmapped` (NEVER fall back to index 0!).
            RuntimeCallSite {
                scope: "base".into(),
                entity_id: None,
                field_path: "output.every".into(),
                file: "/proj/studies/prov.py".into(),
                f_lineno: 3,
                callee_name: "save".into(),
                line_ordinal: 5,
                stack_class: RuntimeStackClass::DirectModule,
                user_stack: vec![],
                evaluated_value: Some(json!(9e-12)),
            },
        ];

        let joined =
            join_provenance_for_file(prov_src, Some("/proj/studies/prov.py"), &schema, &trace);
        assert_eq!(joined[0].editability, EditabilityClass::Unmapped);
        assert_eq!(joined[1].editability, EditabilityClass::Literal);
        assert_eq!(joined[1].value_span.slice(prov_src), Some("2e-12"));
        assert_eq!(joined[2].editability, EditabilityClass::Unmapped);

        // Also test `analyze_script_with_path` filters foreign module traces cleanly.
        let an_path =
            analyze_script_with_path(prov_src, Some("/proj/studies/prov.py"), None, &schema, Some(&trace));
        assert_eq!(an_path.bindings[0].editability, EditabilityClass::Unmapped);
        assert_eq!(an_path.bindings[1].editability, EditabilityClass::Literal);

        // Static bindings must distinguish `stage:pulse_a`, `stage:pulse_b`, `stage:2`, `stage:3` (never `"base"`!).
        let st_an = analyze_script(prov_src, None, &schema, None);
        let stage_scopes: Vec<&str> = st_an
            .bindings
            .iter()
            .filter(|b| b.field_path == "stages.until")
            .map(|b| b.scope.as_str())
            .collect();
        assert_eq!(
            stage_scopes,
            vec!["stage:pulse_a", "stage:pulse_b", "stage:2", "stage:3"],
            "stages with `until=` must NEVER collide into scope=\"base\""
        );
    }

    // ── Finding 7 (Important #3): `.translate(offset_from_config())`, `**kwargs` before alias rename, kwargs-only Box panic fix ──
    {
        // 7a. `.translate(offset_from_config())` zero-unwrap is protected by Option A.
        let tr_src = concat!(
            "import fullmag as fm\n",
            "study = fm.study(\"tr_opt_a\")\n",
            "ring = study.geometry(fm.Box(1e-7, 1e-7, 1e-8).translate(offset_from_config()), name=\"ring\")\n",
        );
        let tr_start = tr_src
            .find("fm.Box(1e-7, 1e-7, 1e-8).translate(offset_from_config())")
            .unwrap();
        let tr_end = tr_start + "fm.Box(1e-7, 1e-7, 1e-8).translate(offset_from_config())".len();
        let tr_bindings = vec![ScriptEntityBinding {
            scope: "base".into(),
            entity_id: Some("ring".into()),
            field_path: "geometry.translation".into(),
            span: ByteRange::new(tr_start, tr_end),
            value_span: ByteRange::new(tr_start, tr_end),
            editability: EditabilityClass::ComplexExpr,
            evaluated_value: None,
            runtime_trace_index: None,
        }];
        let tr_res = compute_surgical_patch(
            tr_src,
            &[ScenePatchOp::SetTranslation {
                scope: "base".into(),
                entity_id: Some("ring".into()),
                field_path: "geometry.translation".into(),
                translation_m: [0.0, 0.0, 0.0],
            }],
            &tr_bindings,
            PatchMode::Preview,
            &[],
            &NoopFragmentProvider,
        );
        assert_eq!(tr_res.applied_ops, 0);
        assert_eq!(tr_res.unpatchable.len(), 1);
        assert_eq!(tr_res.unpatchable[0].editability, EditabilityClass::ComplexExpr);
        assert_eq!(tr_res.patched_source.as_deref(), Some(tr_src));

        // 7b. `**kwargs` checked BEFORE alias rename (`switch_alias: true`).
        let kw_splat_alias_src = concat!(
            "import fullmag as fm\n",
            "study = fm.study(\"splat_alias\")\n",
            "extra = {\"fix_dt\": 5e-13}\n",
            "study.stages.add_run(until=2e-9, dt=1e-13, **extra)\n",
        );
        let kw_an = analyze_script(kw_splat_alias_src, None, &schema, None);
        let kw_res = compute_surgical_patch_with_schema(
            kw_splat_alias_src,
            &[ScenePatchOp::SetKwarg {
                scope: "stage:0".into(),
                entity_id: None,
                field_path: "stages.until".into(),
                param_name: "fix_dt".into(),
                value: json!(2e-13),
                switch_alias: true,
                const_strategy: ConstEditStrategy::Protect,
                force_override: false,
            }],
            &kw_an.bindings,
            PatchMode::Preview,
            &[],
            &NoopFragmentProvider,
            &schema,
        );
        assert_eq!(kw_res.applied_ops, 0);
        assert_eq!(kw_res.unpatchable.len(), 1);
        assert_eq!(kw_res.unpatchable[0].editability, EditabilityClass::UnpackedKwargs);

        // 7c. Kwargs-only `fm.Box(size=...)` vector-axis join (`geometry.x`) must NOT panic on empty positionals.
        let kw_box_src = concat!(
            "import fullmag as fm\n",
            "NM = 1e-9\n",
            "b = fm.Box(size=(100 * NM, 50 * NM, 10 * NM), name=\"b\")\n",
        );
        let kw_box_trace = vec![RuntimeCallSite {
            scope: "base".into(),
            entity_id: Some("b".into()),
            field_path: "geometry.x".into(),
            file: "kwbox.py".into(),
            f_lineno: 3,
            callee_name: "Box".into(),
            line_ordinal: 0,
            stack_class: RuntimeStackClass::DirectModule,
            user_stack: vec![],
            evaluated_value: Some(json!(100e-9)),
        }];
        let kw_box_joined = join_provenance(kw_box_src, &schema, &kw_box_trace);
        assert_eq!(kw_box_joined.len(), 1);
        assert_eq!(kw_box_joined[0].value_span.slice(kw_box_src), Some("100 * NM"));
        assert!(matches!(
            kw_box_joined[0].editability,
            EditabilityClass::UnitScaledLiteral { .. }
        ));
    }

    // ── Finding 9 (Minor #9): First-arg insertion into comment-only multiline call preserves comment ──
    {
        let comment_call_src = concat!(
            "import fullmag as fm\n",
            "study = fm.study(\"comment_only\")\n",
            "study.solver(\n",
            "    # keep solver comment\n",
            ")\n",
        );
        let trace = vec![RuntimeCallSite {
            scope: "base".into(),
            entity_id: None,
            field_path: "solver.dt".into(),
            file: "comment_only.py".into(),
            f_lineno: 3,
            callee_name: "solver".into(),
            line_ordinal: 0,
            stack_class: RuntimeStackClass::DirectModule,
            user_stack: vec![],
            evaluated_value: None,
        }];
        let bindings = join_provenance(comment_call_src, &schema, &trace);
        let res = compute_surgical_patch_with_schema(
            comment_call_src,
            &[ScenePatchOp::SetKwarg {
                scope: "base".into(),
                entity_id: None,
                field_path: "solver.dt".into(),
                param_name: "dt".into(),
                value: json!(1e-13),
                switch_alias: false,
                const_strategy: ConstEditStrategy::Protect,
                force_override: false,
            }],
            &bindings,
            PatchMode::RebaseCheck,
            &[],
            &NoopFragmentProvider,
            &schema,
        );
        assert!(res.rebase_safe, "{:?}", res.rebase_conflicts);
        assert_eq!(res.edits.len(), 1);
        assert_eq!(
            res.edits[0].byte_start, res.edits[0].byte_end,
            "comment-only insertion must be a zero-length edit"
        );
        let patched = res.patched_source.unwrap();
        assert!(
            patched.contains("study.solver(\n    # keep solver comment\n    dt=1e-13,\n)\n"),
            "comment must be preserved cleanly:\n{patched}"
        );
    }

    // ── Finding 10 (Integration Risk): UTF-8 BOM + CRLF + non-BMP emoji `# 🧲` before edited fields ──
    {
        let emoji_src = concat!(
            "\u{feff}",
            "import fullmag as fm\r\n",
            "NM = 1e-9\r\n",
            "# 🧲 magnet parameters — UTF-8 4-byte emoji prefix\r\n",
            "study = fm.study(\"emoji_sync\")\r\n",
            "film = study.geometry(fm.Box(1e-7, 1e-7, 1e-8), name=\"film\")\r\n",
            "film.Ms = 800e3  # 🧲 saturation\r\n",
            "film.mesh(maximum_element_size=20 * NM)\r\n",
        );
        let analysis = analyze_script(emoji_src, None, &schema, None);
        assert!(analysis.style.has_bom);
        assert_eq!(analysis.style.line_ending, LineEnding::Crlf);
        assert!(!analysis.has_syntax_errors);

        let ms_b = analysis
            .bindings
            .iter()
            .find(|b| b.entity_id.as_deref() == Some("film") && b.field_path == "Ms")
            .expect("film.Ms binding");
        assert_eq!(ms_b.value_span.slice(emoji_src), Some("800e3"));

        let mesh_b = analysis
            .bindings
            .iter()
            .find(|b| {
                b.entity_id.as_deref() == Some("film")
                    && b.field_path == "mesh.maximum_element_size"
            })
            .expect("film.mesh binding");
        assert_eq!(mesh_b.value_span.slice(emoji_src), Some("20 * NM"));

        let res = compute_surgical_patch_with_schema(
            emoji_src,
            &[
                ScenePatchOp::UpdateValue {
                    scope: "base".into(),
                    entity_id: Some("film".into()),
                    field_path: "Ms".into(),
                    value: json!(950_000.0),
                    const_strategy: ConstEditStrategy::Protect,
                    force_override: false,
                },
                ScenePatchOp::UpdateValue {
                    scope: "base".into(),
                    entity_id: Some("film".into()),
                    field_path: "mesh.maximum_element_size".into(),
                    value: json!(25e-9),
                    const_strategy: ConstEditStrategy::Protect,
                    force_override: false,
                },
            ],
            &analysis.bindings,
            PatchMode::RebaseCheck,
            &[],
            &NoopFragmentProvider,
            &schema,
        );
        assert!(res.unpatchable.is_empty(), "{:?}", res.unpatchable);
        assert!(res.rebase_safe, "{:?}", res.rebase_conflicts);
        let patched = res.patched_source.unwrap();
        assert!(patched.starts_with('\u{feff}'), "BOM must survive");
        assert!(patched.contains("# 🧲 magnet parameters — UTF-8 4-byte emoji prefix\r\n"));
        assert!(patched.contains("film.Ms = 950e3  # 🧲 saturation\r\n"));
        assert!(patched.contains("film.mesh(maximum_element_size=25 * NM)\r\n"));
        assert!(!patched.replace("\r\n", "").contains('\n'), "CRLF must survive exclusively");
    }
}

#[test]
fn external_audit_fix_round_2_regressions() {
    let schema = task4_schema();

    // ── Fix 1 (Critical #1): `patch_update_value` converts `tolT` <-> `tolA` via `MU0_SI` ──
    {
        // 1a. `UpdateValue` with canonical `field_path: "stage.tolA"` against `tolT=1e-4`.
        let src_tol_t = concat!(
            "import fullmag as fm\n",
            "study = fm.study(\"upd_tol_t\")\n",
            "study.stages.add_relax(algorithm=\"llg_overdamped\", tolT=1e-4)\n",
        );
        let trace_tol_t = vec![RuntimeCallSite {
            scope: "stage:0".into(),
            entity_id: None,
            field_path: "stage.tolA".into(),
            file: "upd_tol_t.py".into(),
            f_lineno: 3,
            callee_name: "add_relax".into(),
            line_ordinal: 0,
            stack_class: RuntimeStackClass::DirectModule,
            user_stack: vec![],
            evaluated_value: Some(json!(1e-4 / MU0_SI)),
        }];
        let bindings_t = join_provenance(src_tol_t, &schema, &trace_tol_t);
        assert_eq!(bindings_t.len(), 1);
        assert_eq!(bindings_t[0].value_span.slice(src_tol_t), Some("1e-4"));

        let res_t = compute_surgical_patch_with_schema(
            src_tol_t,
            &[ScenePatchOp::UpdateValue {
                scope: "stage:0".into(),
                entity_id: None,
                field_path: "stage.tolA".into(),
                value: json!(100.0), // 100 A/m -> 100 * MU0_SI Tesla
                const_strategy: ConstEditStrategy::Protect,
                force_override: false,
            }],
            &bindings_t,
            PatchMode::RebaseCheck,
            &[],
            &NoopFragmentProvider,
            &schema,
        );
        assert!(res_t.unpatchable.is_empty(), "{:?}", res_t.unpatchable);
        assert!(res_t.rebase_safe, "{:?}", res_t.rebase_conflicts);
        let patched_t = res_t.patched_source.unwrap();
        let parsed_t = analyze_script(&patched_t, None, &schema, None);
        let relax_t = parsed_t
            .commands
            .iter()
            .find(|c| c.callee == "study.stages.add_relax")
            .unwrap();
        let tolt_val = relax_t
            .args
            .iter()
            .find(|a| a.name.as_deref() == Some("tolT"))
            .and_then(|a| a.evaluated_value.as_ref())
            .and_then(Value::as_f64)
            .expect("tolT evaluated f64");
        let expected_t = 100.0 * MU0_SI;
        assert!(
            (tolt_val - expected_t).abs() < 1e-10,
            "UpdateValue stage.tolA -> tolT= must convert via MU0_SI; expected {expected_t}, got {tolt_val} in:\n{patched_t}"
        );

        // 1b. `UpdateValue` with `field_path: "stage.tolA"` against `tolT=0.1 * mT` preserves `* mT` in Tesla.
        let src_tol_mt = concat!(
            "import fullmag as fm\n",
            "mT = 1e-3\n",
            "study = fm.study(\"upd_tol_mt\")\n",
            "study.stages.add_relax(algorithm=\"llg_overdamped\", tolT=0.1 * mT)\n",
        );
        let trace_tol_mt = vec![RuntimeCallSite {
            scope: "stage:0".into(),
            entity_id: None,
            field_path: "stage.tolA".into(),
            file: "upd_tol_mt.py".into(),
            f_lineno: 4,
            callee_name: "add_relax".into(),
            line_ordinal: 0,
            stack_class: RuntimeStackClass::DirectModule,
            user_stack: vec![],
            evaluated_value: Some(json!(1e-4 / MU0_SI)),
        }];
        let bindings_mt = join_provenance(src_tol_mt, &schema, &trace_tol_mt);
        assert_eq!(bindings_mt[0].value_span.slice(src_tol_mt), Some("0.1 * mT"));
        let res_mt = compute_surgical_patch_with_schema(
            src_tol_mt,
            &[ScenePatchOp::UpdateValue {
                scope: "stage:0".into(),
                entity_id: None,
                field_path: "stage.tolA".into(),
                value: json!(100.0), // 100 A/m -> ~0.1256637 * mT
                const_strategy: ConstEditStrategy::Protect,
                force_override: false,
            }],
            &bindings_mt,
            PatchMode::RebaseCheck,
            &[],
            &NoopFragmentProvider,
            &schema,
        );
        assert!(res_mt.unpatchable.is_empty(), "{:?}", res_mt.unpatchable);
        assert!(res_mt.rebase_safe, "{:?}", res_mt.rebase_conflicts);
        let patched_mt = res_mt.patched_source.unwrap();
        assert!(
            patched_mt.contains("* mT)"),
            "UpdateValue against tolT=0.1 * mT must preserve `* mT`:\n{patched_mt}"
        );
        let parsed_mt = analyze_script(&patched_mt, None, &schema, None);
        let relax_mt = parsed_mt
            .commands
            .iter()
            .find(|c| c.callee == "study.stages.add_relax")
            .unwrap();
        let tolt_mt_val = relax_mt
            .args
            .iter()
            .find(|a| a.name.as_deref() == Some("tolT"))
            .and_then(|a| a.evaluated_value.as_ref())
            .and_then(Value::as_f64)
            .expect("tolT * mT evaluated f64");
        assert!(
            (tolt_mt_val - expected_t).abs() < 1e-10,
            "expected {expected_t} T from mT expr, got {tolt_mt_val} in:\n{patched_mt}"
        );

        // 1c. Reverse `UpdateValue` with `field_path: "stage.tolT"` against `tolA=1e-4` converts via `/ MU0_SI`.
        let src_tol_a = concat!(
            "import fullmag as fm\n",
            "study = fm.study(\"upd_tol_a\")\n",
            "study.stages.add_relax(algorithm=\"llg_overdamped\", tolA=1e-4)\n",
        );
        let trace_tol_a = vec![RuntimeCallSite {
            scope: "stage:0".into(),
            entity_id: None,
            field_path: "stage.tolT".into(),
            file: "upd_tol_a.py".into(),
            f_lineno: 3,
            callee_name: "add_relax".into(),
            line_ordinal: 0,
            stack_class: RuntimeStackClass::DirectModule,
            user_stack: vec![],
            evaluated_value: Some(json!(1e-4 * MU0_SI)),
        }];
        let bindings_a = join_provenance(src_tol_a, &schema, &trace_tol_a);
        let res_a = compute_surgical_patch_with_schema(
            src_tol_a,
            &[ScenePatchOp::UpdateValue {
                scope: "stage:0".into(),
                entity_id: None,
                field_path: "stage.tolT".into(),
                value: json!(100.0 * MU0_SI), // Tesla -> 100.0 A/m
                const_strategy: ConstEditStrategy::Protect,
                force_override: false,
            }],
            &bindings_a,
            PatchMode::RebaseCheck,
            &[],
            &NoopFragmentProvider,
            &schema,
        );
        assert!(res_a.unpatchable.is_empty(), "{:?}", res_a.unpatchable);
        assert!(res_a.rebase_safe, "{:?}", res_a.rebase_conflicts);
        let patched_a = res_a.patched_source.unwrap();
        let parsed_a = analyze_script(&patched_a, None, &schema, None);
        let relax_a = parsed_a
            .commands
            .iter()
            .find(|c| c.callee == "study.stages.add_relax")
            .unwrap();
        let tola_val = relax_a
            .args
            .iter()
            .find(|a| a.name.as_deref() == Some("tolA"))
            .and_then(|a| a.evaluated_value.as_ref())
            .and_then(Value::as_f64)
            .expect("tolA evaluated f64");
        assert!(
            (tola_val - 100.0).abs() < 1e-6,
            "UpdateValue stage.tolT -> tolA= must convert via / MU0_SI; expected 100.0, got {tola_val} in:\n{patched_a}"
        );
    }

    // ── Fix 2 (Important #2): Rebase rejects callee drift and unknown-handle receiver drift ──
    {
        let s0 = concat!(
            "import fullmag as fm\n",
            "NM = 1e-9\n",
            "study = fm.study(\"callee_drift\")\n",
            "film = study.geometry(fm.Box(1e-7, 1e-7, 1e-8), name=\"film\")\n",
            "film.Ku1 = 50e3\n",
            "film.mesh(hmax=20 * NM)\n",
            "study.stages.add_run(until=2e-9)\n",
        );
        let stale = analyze_script(s0, None, &schema, None).bindings;

        // 2a. Call callee drift: `film.mesh(hmax=20 * NM)` -> `film.plot(hmax=20 * NM)` (same byte length!).
        let s_plot = s0.replace("film.mesh(", "film.plot(");
        let res_plot = compute_surgical_patch_with_schema(
            &s_plot,
            &[ScenePatchOp::UpdateValue {
                scope: "base".into(),
                entity_id: Some("film".into()),
                field_path: "mesh.hmax".into(),
                value: json!(25e-9),
                const_strategy: ConstEditStrategy::Protect,
                force_override: false,
            }],
            &stale,
            PatchMode::RebaseCheck,
            &[],
            &NoopFragmentProvider,
            &schema,
        );
        assert!(
            !res_plot.rebase_safe,
            "drifting film.mesh -> film.plot MUST fail rebase_check"
        );
        assert!(!res_plot.rebase_conflicts.is_empty());
        assert_eq!(res_plot.applied_ops, 0);
        assert_eq!(res_plot.patched_source.as_deref(), Some(s_plot.as_str()));

        // 2b. Call callee drift: `study.stages.add_run(until=2e-9)` -> `study.stages.add_xyz(until=2e-9)`.
        let s_xyz = s0.replace("add_run(", "add_xyz(");
        let res_xyz = compute_surgical_patch_with_schema(
            &s_xyz,
            &[ScenePatchOp::UpdateValue {
                scope: "stage:0".into(),
                entity_id: None,
                field_path: "stages.until".into(),
                value: json!(5e-9),
                const_strategy: ConstEditStrategy::Protect,
                force_override: false,
            }],
            &stale,
            PatchMode::RebaseCheck,
            &[],
            &NoopFragmentProvider,
            &schema,
        );
        assert!(
            !res_xyz.rebase_safe,
            "drifting add_run -> add_xyz MUST fail rebase_check"
        );
        assert!(!res_xyz.rebase_conflicts.is_empty());
        assert_eq!(res_xyz.applied_ops, 0);
        assert_eq!(res_xyz.patched_source.as_deref(), Some(s_xyz.as_str()));

        // 2c. Unknown-handle receiver drift on attribute assignment: `film.Ku1 = 50e3` -> `misc.Ku1 = 50e3`.
        let s_misc_attr = s0.replace("film.Ku1", "misc.Ku1");
        let res_misc_attr = compute_surgical_patch_with_schema(
            &s_misc_attr,
            &[ScenePatchOp::UpdateValue {
                scope: "base".into(),
                entity_id: Some("film".into()),
                field_path: "Ku1".into(),
                value: json!(80_000.0),
                const_strategy: ConstEditStrategy::Protect,
                force_override: false,
            }],
            &stale,
            PatchMode::RebaseCheck,
            &[],
            &NoopFragmentProvider,
            &schema,
        );
        assert!(
            !res_misc_attr.rebase_safe,
            "drifting film.Ku1 -> misc.Ku1 MUST fail rebase_check"
        );
        assert!(!res_misc_attr.rebase_conflicts.is_empty());
        assert_eq!(res_misc_attr.applied_ops, 0);
        assert_eq!(
            res_misc_attr.patched_source.as_deref(),
            Some(s_misc_attr.as_str())
        );

        // 2d. Unknown-handle receiver drift on call: `film.mesh(hmax=20 * NM)` -> `misc.mesh(hmax=20 * NM)`.
        let s_misc_call = s0.replace("film.mesh(", "misc.mesh(");
        let res_misc_call = compute_surgical_patch_with_schema(
            &s_misc_call,
            &[ScenePatchOp::UpdateValue {
                scope: "base".into(),
                entity_id: Some("film".into()),
                field_path: "mesh.hmax".into(),
                value: json!(25e-9),
                const_strategy: ConstEditStrategy::Protect,
                force_override: false,
            }],
            &stale,
            PatchMode::RebaseCheck,
            &[],
            &NoopFragmentProvider,
            &schema,
        );
        assert!(
            !res_misc_call.rebase_safe,
            "drifting film.mesh -> misc.mesh MUST fail rebase_check"
        );
        assert!(!res_misc_call.rebase_conflicts.is_empty());
        assert_eq!(res_misc_call.applied_ops, 0);
        assert_eq!(
            res_misc_call.patched_source.as_deref(),
            Some(s_misc_call.as_str())
        );
    }

    // ── Fix 3 (Important #3): Stage calls and multi-entity lists/tuples are NEVER auto-removable cascade ──
    {
        // 3a. Stage call referencing `"film"` must NOT be auto-removed during cascade delete.
        let stage_ref_src = concat!(
            "import fullmag as fm\n",
            "study = fm.study(\"stage_ref\")\n",
            "film = study.geometry(fm.Box(1e-7, 1e-7, 1e-8), name=\"film\")\n",
            "study.stages.add_run(until=2e-9, drive=fm.DriveActivation(target=\"film\"))\n",
        );
        let stage_prev = scan_delete_references(stage_ref_src, "film", None, &[]);
        assert!(!stage_prev.safe_to_delete_without_cascade);
        assert!(
            !stage_prev.can_cascade_delete_cleanly,
            "stage creation call must never be auto-removable: {:?}",
            stage_prev.references
        );
        assert!(stage_prev.references.iter().all(|h| !h.auto_removable));
        let stage_del = compute_surgical_patch(
            stage_ref_src,
            &[ScenePatchOp::DeleteEntity {
                entity_id: "film".into(),
                handle_var: None,
                region_ids: vec![],
                confirmed_cascade: true,
            }],
            &[],
            PatchMode::RebaseCheck,
            &[],
            &NoopFragmentProvider,
        );
        assert_eq!(stage_del.applied_ops, 0);
        assert_eq!(stage_del.unpatchable.len(), 1);
        assert!(!stage_del.rebase_safe);
        assert_eq!(stage_del.patched_source.as_deref(), Some(stage_ref_src));

        // 3b. Multi-entity `list` call must NOT be auto-removed during cascade delete.
        let multi_list_src = concat!(
            "import fullmag as fm\n",
            "study = fm.study(\"multi_list\")\n",
            "film = study.geometry(fm.Box(1e-7, 1e-7, 1e-8), name=\"film\")\n",
            "other = study.geometry(fm.Box(1e-7, 1e-7, 1e-8), name=\"other\")\n",
            "study.current_transport(domain=[fm.RegionRef(\"film\"), fm.RegionRef(\"other\")])\n",
        );
        let list_prev = scan_delete_references(multi_list_src, "film", None, &[]);
        assert!(!list_prev.safe_to_delete_without_cascade);
        assert!(
            !list_prev.can_cascade_delete_cleanly,
            "multi-entity list call must never be auto-removable: {:?}",
            list_prev.references
        );
        assert!(list_prev.references.iter().all(|h| !h.auto_removable));
        let list_del = compute_surgical_patch(
            multi_list_src,
            &[ScenePatchOp::DeleteEntity {
                entity_id: "film".into(),
                handle_var: None,
                region_ids: vec![],
                confirmed_cascade: true,
            }],
            &[],
            PatchMode::RebaseCheck,
            &[],
            &NoopFragmentProvider,
        );
        assert_eq!(list_del.applied_ops, 0);
        assert_eq!(list_del.unpatchable.len(), 1);
        assert!(!list_del.rebase_safe);
        assert_eq!(list_del.patched_source.as_deref(), Some(multi_list_src));

        // 3c. Single-entity list & pairwise RKKY coupling remain auto-removable cleanly.
        let ok_cascade_src = concat!(
            "import fullmag as fm\n",
            "study = fm.study(\"ok_cascade\")\n",
            "film = study.geometry(fm.Box(1e-7, 1e-7, 1e-8), name=\"film\")\n",
            "other = study.geometry(fm.Box(1e-7, 1e-7, 1e-8), name=\"other\")\n",
            "study.current_transport(domain=[fm.RegionRef(\"film\")])\n",
            "study.add_rkky_coupling(\"film\", \"other\", J=-1e-3)\n",
        );
        let ok_prev = scan_delete_references(ok_cascade_src, "film", None, &[]);
        assert!(ok_prev.can_cascade_delete_cleanly);
        assert!(ok_prev.references.iter().all(|h| h.auto_removable));
    }

    // ── Fix 4 (Minor #4): Handle epoch closes at `end_byte()` so `m = wrap(m)` RHS refs old entity ──
    {
        let rhs_self_src = concat!(
            "import fullmag as fm\n",
            "study = fm.study(\"rhs_self\")\n",
            "m = study.geometry(fm.Box(1e-7, 1e-7, 1e-8), name=\"layer_a\")\n",
            "m.Ms = 800e3\n",
            "m = wrap(m)\n",
            "m.Ms = 999e3\n",
        );
        let prev = scan_delete_references(rhs_self_src, "layer_a", None, &[]);
        assert!(
            !prev.safe_to_delete_without_cascade,
            "RHS self-reference `m = wrap(m)` must be detected as a reference to `layer_a`"
        );
        assert!(
            prev.references
                .iter()
                .any(|h| h.matched_token == "m" && h.snippet.contains("m = wrap(m)")),
            "expected hit on `m = wrap(m)`, got {:?}",
            prev.references
        );
        // `m.Ms = 999e3` after `m = wrap(m)` must NOT be owned or attributed to `layer_a`.
        assert_eq!(prev.owned_statement_spans.len(), 2);
        assert!(
            !prev.references.iter().any(|h| h.snippet.contains("999e3")),
            "post-reassignment `m.Ms = 999e3` must not be attributed to `layer_a`: {:?}",
            prev.references
        );

        // Also check `m = study.geometry(m.clone(), name="layer_b")`: RHS `m.clone()` belongs to `layer_a`,
        // while subsequent `m.Ms = 1.6e6` resolves to `layer_b`.
        let clone_rebind_src = concat!(
            "import fullmag as fm\n",
            "study = fm.study(\"clone_rebind\")\n",
            "m = study.geometry(fm.Box(1e-7, 1e-7, 1e-8), name=\"layer_a\")\n",
            "m = study.geometry(m.clone(), name=\"layer_b\")\n",
            "m.Ms = 1.6e6\n",
        );
        let prev_clone = scan_delete_references(clone_rebind_src, "layer_a", None, &[]);
        assert!(
            prev_clone
                .references
                .iter()
                .any(|h| h.matched_token == "m" && h.snippet.contains("m.clone()")),
            "RHS `m.clone()` in rebinding statement must reference `layer_a`: {:?}",
            prev_clone.references
        );
        let an_clone = analyze_script(clone_rebind_src, None, &schema, None);
        let ms_b = an_clone
            .bindings
            .iter()
            .find(|b| b.field_path == "Ms")
            .expect("m.Ms binding");
        assert_eq!(ms_b.entity_id.as_deref(), Some("layer_b"));
    }
}

#[test]
fn multi_assignment_disambiguates_via_runtime_trace_and_blocks_ambiguous_static() {
    let schema = task4_schema();
    let src = concat!(
        "import fullmag as fm\n",
        "study = fm.study(\"dup_ms\")\n",
        "film = study.geometry(fm.Box(1e-7, 1e-7, 1e-8), name=\"film\")\n",
        "film.Ms = 800e3\n",
        "film.Ms = 860e3\n",
    );

    let op = ScenePatchOp::UpdateValue {
        scope: "base".into(),
        entity_id: Some("film".into()),
        field_path: "Ms".into(),
        value: json!(920e3),
        const_strategy: ConstEditStrategy::Protect,
        force_override: false,
    };

    // 1. Static CST bindings WITHOUT runtime_trace -> MUST fail closed (ambiguous multi-assignment).
    let static_analysis = analyze_script(src, None, &schema, None);
    let static_res = compute_surgical_patch(
        src,
        std::slice::from_ref(&op),
        &static_analysis.bindings,
        PatchMode::Preview,
        &[],
        &NoopFragmentProvider,
    );
    assert_eq!(static_res.applied_ops, 0, "ambiguous static multi-assignment must not patch");
    assert_eq!(static_res.unpatchable.len(), 1);
    assert!(
        static_res.unpatchable[0].reason.contains("Ambiguous"),
        "expected ambiguity reason, got: {}",
        static_res.unpatchable[0].reason
    );
    assert!(static_res.edits.is_empty());
    assert!(!static_res.rebase_safe);
    assert_eq!(static_res.patched_source.as_deref(), Some(src));

    // 2. Runtime-trace confirmed order (line 4 then line 5) -> MUST edit ONLY line 5 (effective write).
    let trace = vec![
        RuntimeCallSite {
            scope: "base".into(),
            entity_id: Some("film".into()),
            field_path: "Ms".into(),
            file: "dup_ms.py".into(),
            f_lineno: 4,
            line_ordinal: 0,
            callee_name: "__setattr__:Ms".into(),
            stack_class: RuntimeStackClass::DirectModule,
            user_stack: Vec::new(),
            evaluated_value: Some(json!(800e3)),
        },
        RuntimeCallSite {
            scope: "base".into(),
            entity_id: Some("film".into()),
            field_path: "Ms".into(),
            file: "dup_ms.py".into(),
            f_lineno: 5,
            line_ordinal: 0,
            callee_name: "__setattr__:Ms".into(),
            stack_class: RuntimeStackClass::DirectModule,
            user_stack: Vec::new(),
            evaluated_value: Some(json!(860e3)),
        },
    ];
    let traced_analysis = analyze_script(src, None, &schema, Some(&trace));
    let traced_res = compute_surgical_patch(
        src,
        std::slice::from_ref(&op),
        &traced_analysis.bindings,
        PatchMode::Preview,
        &[],
        &NoopFragmentProvider,
    );
    assert_eq!(traced_res.applied_ops, 1, "runtime_trace must disambiguate to effective last write");
    assert!(traced_res.unpatchable.is_empty());
    let patched = traced_res.patched_source.expect("patched source");
    assert!(
        patched.contains("film.Ms = 800e3\nfilm.Ms = 920e3\n"),
        "must preserve earlier dead write and patch ONLY the effective last write, got:\n{patched}"
    );

    // 3. If the last executed write is Unmapped (e.g. from an imported helper), MUST fail closed
    //    rather than falling back to the earlier top-level assignment!
    let helper_override_trace = vec![
        trace[0].clone(),
        RuntimeCallSite {
            scope: "base".into(),
            entity_id: Some("film".into()),
            field_path: "Ms".into(),
            file: "helpers/override_ms.py".into(),
            f_lineno: 12,
            line_ordinal: 0,
            callee_name: "__setattr__:Ms".into(),
            stack_class: RuntimeStackClass::HelperIndirected,
            user_stack: Vec::new(),
            evaluated_value: Some(json!(900e3)),
        },
    ];
    let helper_bindings =
        join_provenance_for_file(src, Some("dup_ms.py"), &schema, &helper_override_trace);
    let helper_res = compute_surgical_patch(
        src,
        std::slice::from_ref(&op),
        &helper_bindings,
        PatchMode::Preview,
        &[],
        &NoopFragmentProvider,
    );
    assert_eq!(helper_res.applied_ops, 0);
    assert_eq!(helper_res.unpatchable.len(), 1);
    assert_eq!(helper_res.unpatchable[0].editability, EditabilityClass::Unmapped);
}

#[test]
fn unit_factor_requires_proven_origin_rejects_foreign_import_and_bare_symbol() {
    let schema = task4_schema();

    // 1. Foreign import `from calibration import NM` MUST NOT be treated as a 1e-9 SI unit!
    let foreign_src = concat!(
        "import fullmag as fm\n",
        "from calibration import NM\n",
        "study = fm.study(\"foreign_unit\")\n",
        "film = study.geometry(fm.Box(1e-7, 1e-7, 1e-8), name=\"film\")\n",
        "film.mesh(maximum_element_size=20 * NM)\n",
    );
    let foreign_an = analyze_script(foreign_src, None, &schema, None);
    let foreign_b = foreign_an
        .bindings
        .iter()
        .find(|b| b.field_path.contains("maximum_element_size"))
        .expect("maximum_element_size binding");
    assert_eq!(
        foreign_b.editability,
        EditabilityClass::ComplexExpr,
        "`from calibration import NM` must NOT resolve as UnitScaledLiteral: {:?}",
        foreign_b.editability
    );

    // 2. Bare undefined symbol `NM` without definition or fullmag import -> ComplexExpr.
    let bare_src = concat!(
        "import fullmag as fm\n",
        "study = fm.study(\"bare_unit\")\n",
        "film = study.geometry(fm.Box(1e-7, 1e-7, 1e-8), name=\"film\")\n",
        "film.mesh(maximum_element_size=20 * NM)\n",
    );
    let bare_an = analyze_script(bare_src, None, &schema, None);
    let bare_b = bare_an
        .bindings
        .iter()
        .find(|b| b.field_path.contains("maximum_element_size"))
        .expect("maximum_element_size binding");
    assert_eq!(bare_b.editability, EditabilityClass::ComplexExpr);

    // 3. Foreign module aliased as `units` -> `20 * units.nm` MUST NOT resolve as UnitScaledLiteral!
    let foreign_mod_src = concat!(
        "import fullmag as fm\n",
        "import calibration as units\n",
        "study = fm.study(\"foreign_units_mod\")\n",
        "film = study.geometry(fm.Box(1e-7, 1e-7, 1e-8), name=\"film\")\n",
        "film.mesh(maximum_element_size=20 * units.nm)\n",
    );
    let foreign_mod_an = analyze_script(foreign_mod_src, None, &schema, None);
    let foreign_mod_b = foreign_mod_an
        .bindings
        .iter()
        .find(|b| b.field_path.contains("maximum_element_size"))
        .expect("maximum_element_size binding");
    assert_eq!(foreign_mod_b.editability, EditabilityClass::ComplexExpr);

    // 3b. Local override shadowing imported `from fullmag.units import nm; nm = 42.0` -> ComplexExpr!
    let shadowed_src = concat!(
        "import fullmag as fm\n",
        "from fullmag.units import nm\n",
        "nm = 42.0\n",
        "study = fm.study(\"shadowed_unit\")\n",
        "film = study.geometry(fm.Box(1e-7, 1e-7, 1e-8), name=\"film\")\n",
        "film.mesh(maximum_element_size=20 * nm)\n",
    );
    let shadowed_an = analyze_script(shadowed_src, None, &schema, None);
    let shadowed_b = shadowed_an
        .bindings
        .iter()
        .find(|b| b.field_path.contains("maximum_element_size"))
        .expect("maximum_element_size binding");
    assert_eq!(
        shadowed_b.editability,
        EditabilityClass::ComplexExpr,
        "local `nm = 42.0` must shadow `from fullmag.units import nm`: {:?}",
        shadowed_b.editability
    );

    // 4. Proven origins DO resolve as UnitScaledLiteral:
    //    local canonical literal, `from fullmag.units`, `from fullmag.constants`,
    //    `import fullmag as fm; fm.units.nm`, `import fullmag.units as u; u.nm`.
    let proven_cases = [
        (
            "import fullmag as fm\nNM = 1e-9\nstudy = fm.study(\"p1\")\nfilm = study.geometry(fm.Box(1e-7, 1e-7, 1e-8), name=\"film\")\nfilm.mesh(maximum_element_size=20 * NM)\n",
            "NM",
        ),
        (
            "import fullmag as fm\nfrom fullmag.units import nm\nstudy = fm.study(\"p2\")\nfilm = study.geometry(fm.Box(1e-7, 1e-7, 1e-8), name=\"film\")\nfilm.mesh(maximum_element_size=20 * nm)\n",
            "nm",
        ),
        (
            "import fullmag as fm\nfrom fullmag.constants import nm\nstudy = fm.study(\"p3\")\nfilm = study.geometry(fm.Box(1e-7, 1e-7, 1e-8), name=\"film\")\nfilm.mesh(maximum_element_size=20 * nm)\n",
            "nm",
        ),
        (
            "import fullmag as fm\nstudy = fm.study(\"p4\")\nfilm = study.geometry(fm.Box(1e-7, 1e-7, 1e-8), name=\"film\")\nfilm.mesh(maximum_element_size=20 * fm.units.nm)\n",
            "fm.units.nm",
        ),
        (
            "import fullmag as fm\nimport fullmag.units as u\nstudy = fm.study(\"p5\")\nfilm = study.geometry(fm.Box(1e-7, 1e-7, 1e-8), name=\"film\")\nfilm.mesh(maximum_element_size=20 * u.nm)\n",
            "u.nm",
        ),
    ];
    for (src, expected_sym) in proven_cases {
        let an = analyze_script(src, None, &schema, None);
        let b = an
            .bindings
            .iter()
            .find(|b| b.field_path.contains("maximum_element_size"))
            .expect("maximum_element_size binding");
        assert_eq!(
            b.editability,
            EditabilityClass::UnitScaledLiteral {
                factor_symbol: expected_sym.into(),
                scale_si: 1e-9,
            },
            "expected proven UnitScaledLiteral({expected_sym}) for:\n{src}"
        );
    }
}
