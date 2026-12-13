import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

import {
  canonicalizeScenarioYaml,
  parseScenarioManifestYaml,
  validateScenarioDraftInput,
  validateScenarioManifest,
  validateScenarioManifestYaml,
  validateUiStagesManifest,
  type FunctionalVerdict,
  type GuardianReport,
  type SemanticTargetLocator,
  type StageBarrierSpec,
  type UiActionSpec,
  type UiGuardianPolicy,
  type UiSeedSpec,
  type UiStageSpec,
  type VisualHygieneStatus,
  type VisualHygieneVerdict,
  type WebGlProfile,
} from "../dist/index.js";

const __dirname = path.dirname(fileURLToPath(import.meta.url));

test("accepts valid v4 UI manifest with ui_seed, ui_stages, and ui_guardian_policy and round-trips YAML", () => {
  const webglProfile: WebGlProfile = "swiftshader";
  const hygieneStatus: VisualHygieneStatus = "clean";
  const hygieneVerdict: VisualHygieneVerdict = hygieneStatus;
  const functionalVerdict: FunctionalVerdict = "passed";
  assert.equal(hygieneVerdict, "clean");
  assert.equal(functionalVerdict, "passed");

  const uiSeed: UiSeedSpec = {
    kind: "fms_archive",
    archive_path: "fixtures/auto_seed.fms",
    restore_mode: "resume",
    workspace_state_path: "fixtures/auto_seed.workspace.json",
  };
  const uiGuardianPolicy: UiGuardianPolicy = {
    quick_on_every_stage: true,
    full_matrix_stages: ["stage_1"],
    viewports: ["1440x900", "1024x768"],
    themes: ["dark", "light"],
    check_reduced_transparency: true,
    fail_on_warning: false,
    expected_console_errors: ["ResizeObserver loop completed"],
    expected_http_errors: [
      {
        method: "GET",
        path_pattern: "/v2/sessions/current/simulation/preparation",
        status: 404,
        max_count: 2,
      },
    ],
  };
  const uiStages: readonly UiStageSpec[] = [
    {
      stage_id: "stage_1",
      title: "Apply Ms in Inspector",
      setup_actions: [
        {
          kind: "numeric_commit",
          target: { strategy: "form_label", scope: "#fm-inspector", label: "Ms" },
          value: "860e3",
          commit_via: "Enter",
        },
      ],
      seal_action: {
        kind: "inspector_apply",
        target: {
          strategy: "scoped_testid",
          scope: "#fm-inspector",
          testid: "inspector-apply-button",
        },
        assert_dom_root_preserved: true,
      },
      barriers: [{ kind: "scene_revision_advance", min_delta: 1 }],
      assertions: [
        {
          kind: "dom_text_contains",
          target: {
            strategy: "scoped_testid",
            scope: "#fm-inspector",
            testid: "inspector-dirty-badge",
          },
          absent: true,
        },
      ],
      guardian_checkpoint: "full_matrix",
      notes: "Verifies .fm-inspector DOM root preservation across staged Apply",
    },
  ];

  const res = validateScenarioDraftInput({
    scenario_id: "control-room-fem-inspector",
    title: "Inspector FEM E2E",
    goal: "Verify staged Ms edit, mesh build, and FEM solve in Control Room.",
    author: "qa-engineer",
    base_version_id: "ver_prev_01",
    mode: "ui",
    ui_scope: "interface_and_solver",
    target: "fullmag-control-room",
    profile: "fullmag-chromium",
    timeout_s: 240,
    webgl_profile: webglProfile,
    ui_seed: uiSeed,
    ui_guardian_policy: uiGuardianPolicy,
    steps: [{ step_id: "stage_1", action: "Apply Ms in Inspector" }],
    assertions: [{ assertion_id: "a1", step_id: "stage_1", kind: "solver.completed" }],
    ui_stages: uiStages,
  });

  assert.equal(res.ok, true, JSON.stringify(res.errors));
  assert.ok(res.manifest);
  assert.equal(res.manifest.webgl_profile, "swiftshader");
  assert.deepEqual(res.manifest.ui_seed, uiSeed);
  assert.deepEqual(res.manifest.ui_guardian_policy, uiGuardianPolicy);
  assert.deepEqual(res.manifest.ui_stages, uiStages);

  const yamlText = canonicalizeScenarioYaml(res.manifest);
  const reparsed = parseScenarioManifestYaml(yamlText);
  assert.deepEqual(reparsed, res.manifest);
});

test("accepts id/name YAML aliases (Ruling P3-R1) and pure v4 ui_stages YAML manifests", () => {
  const specYaml = `
schema_version: "testlab/v1"
id: control-room-fem-inspector-and-solve
name: "Control Room: Edycja materiału FEM w Inspectorze, budowa siatki i przebieg solvera"
mode: ui
ui_scope: interface_and_solver
webgl_profile: nvidia_egl
ui_seed:
  kind: python_script
  script_path: fixtures/auto_seed.py
  workspace_state_path: fixtures/auto_seed.workspace.json
ui_guardian_policy:
  quick_on_every_stage: true
  full_matrix_stages: ["stage_2", "stage_3"]
  viewports: ["1920x1080", "1440x900", "1280x800", "1024x768", "720x1000"]
  themes: ["dark", "light"]
  check_reduced_transparency: true
  fail_on_warning: false
ui_stages:
  - stage_id: stage_1
    title: "Wybór falowodu i zatwierdzenie Ms = 860 kA/m w Inspectorze"
    setup_actions:
      - kind: click
        target: { strategy: scene_node, label: "Waveguide", node_kind: "object" }
      - kind: numeric_commit
        target: { strategy: form_label, scope: "#fm-inspector", label: "Saturation magnetization Ms" }
        value: "860e3"
        commit_via: Enter
    seal_action:
      kind: inspector_apply
      target: { strategy: scoped_testid, scope: "#fm-inspector", testid: "inspector-apply-button" }
      assert_dom_root_preserved: true
    barriers:
      - kind: scene_revision_advance
        min_delta: 1
    assertions:
      - kind: dom_text_contains
        target: { strategy: scoped_testid, scope: "#fm-inspector", testid: "inspector-dirty-badge" }
        absent: true
    guardian_checkpoint: quick
  - stage_id: stage_2
    title: "Zbudowanie siatki współdzielonej FEM z Airboxem"
    setup_actions: []
    seal_action:
      kind: click
      target: { strategy: action_id, action_id: "meshing.build_shared_domain" }
    barriers:
      - kind: mesh_build_completed
        timeout_ms: 60000
      - kind: field_revision_rendered
    assertions:
      - kind: viewport_3d_healthy
        min_pixel_entropy_bits: 0.45
    guardian_checkpoint: full_matrix
  - stage_id: stage_3
    title: "Uruchomienie relaksacji FEM CPU i weryfikacja wykresu energii"
    setup_actions: []
    seal_action:
      kind: click
      target: { strategy: action_id, action_id: "simulation.run" }
    barriers:
      - kind: simulation_run_completed
        timeout_ms: 180000
      - kind: field_revision_rendered
    assertions:
      - kind: echarts_non_empty
        target: { strategy: scoped_testid, testid: "analysis-energy-chart" }
    guardian_checkpoint: full_matrix
`;

  const yamlRes = validateScenarioManifestYaml(specYaml);
  assert.equal(yamlRes.ok, true, JSON.stringify(yamlRes.errors));
  assert.equal(yamlRes.manifest?.scenario_id, "control-room-fem-inspector-and-solve");
  assert.equal(
    yamlRes.manifest?.title,
    "Control Room: Edycja materiału FEM w Inspectorze, budowa siatki i przebieg solvera",
  );
  assert.equal(yamlRes.manifest?.webgl_profile, "nvidia_egl");
  assert.equal(yamlRes.manifest?.ui_stages?.length, 3);

  const aliasStageCheck = validateUiStagesManifest({
    id: "aliased-ui-smoke",
    name: "Aliased UI Smoke",
    mode: "ui",
    ui_scope: "interface_only",
    ui_seed: { kind: "empty_workspace", workspace_state_path: "fixtures/auto_seed.workspace.json" },
    ui_stages: [],
  } as unknown as Partial<import("../dist/index.js").ScenarioManifestV1>);
  assert.equal(aliasStageCheck.ok, true, JSON.stringify(aliasStageCheck.errors));

  const manifestAliasRes = validateScenarioManifest({
    schema_version: "testlab/v1",
    id: "aliased-manifest-check",
    name: "Aliased Manifest Check",
    mode: "ui",
    ui_scope: "interface_only",
    ui_seed: { kind: "empty_workspace" },
    ui_stages: [
      {
        stage_id: "open_new_project",
        title: "Click New Project from Start Screen",
        setup_actions: [],
        seal_action: {
          kind: "click",
          target: { strategy: "aria_role", role: "menuitem", name: "New Project" },
        },
        barriers: [{ kind: "project_lifecycle_state", expected_state: "Untitled project" }],
        assertions: [],
        guardian_checkpoint: "quick",
      },
    ],
  });
  assert.equal(manifestAliasRes.ok, true, JSON.stringify(manifestAliasRes.errors));
  assert.equal(manifestAliasRes.manifest?.scenario_id, "aliased-manifest-check");
});

test("rejects path traversal, absolute paths, drive letters, and backslashes in ui_seed", () => {
  const unsafePaths = [
    "../outside.py",
    "fixtures/../../outside.py",
    "/etc/passwd",
    "\\Windows\\System32\\cmd.exe",
    "..\\outside.py",
    "fixtures\\auto_seed.py",
    "C:/outside.py",
    "C:\\outside.py",
    "./fixtures/auto_seed.py",
    "",
    "   ",
  ];

  for (const badPath of unsafePaths) {
    const pyRes = validateUiStagesManifest({
      scenario_id: "bad-ui-script",
      mode: "ui",
      ui_scope: "interface_only",
      ui_seed: { kind: "python_script", script_path: badPath },
      ui_stages: [],
    });
    assert.equal(pyRes.ok, false, `Expected script_path=${JSON.stringify(badPath)} to be rejected`);
    assert.ok(pyRes.errors.some((e) => e.field.includes("script_path")));

    const fmsRes = validateUiStagesManifest({
      scenario_id: "bad-ui-fms",
      mode: "ui",
      ui_scope: "interface_only",
      ui_seed: { kind: "fms_archive", archive_path: badPath },
      ui_stages: [],
    });
    assert.equal(fmsRes.ok, false, `Expected archive_path=${JSON.stringify(badPath)} to be rejected`);
    assert.ok(fmsRes.errors.some((e) => e.field.includes("archive_path")));

    const wsRes = validateUiStagesManifest({
      scenario_id: "bad-ui-ws",
      mode: "ui",
      ui_scope: "interface_only",
      ui_seed: { kind: "empty_workspace", workspace_state_path: badPath },
      ui_stages: [],
    });
    assert.equal(
      wsRes.ok,
      false,
      `Expected workspace_state_path=${JSON.stringify(badPath)} to be rejected`,
    );
    assert.ok(wsRes.errors.some((e) => e.field.includes("workspace_state_path")));
  }
});

test("validates all SemanticTargetLocator strategies, UiActionSpec kinds, and all 6 StageBarrierSpec kinds", () => {
  const locators: readonly SemanticTargetLocator[] = [
    { strategy: "action_id", action_id: "simulation.run" },
    { strategy: "command_id", command_id: "workbench.new_project" },
    { strategy: "scene_node", node_id: "obj_1", label: "Box 1", node_kind: "object" },
    { strategy: "scoped_testid", scope: "#fm-inspector", testid: "apply-btn" },
    { strategy: "aria_role", role: "menuitem", name: "New Project" },
    { strategy: "form_label", scope: "#fm-inspector", label: "Ms" },
    { strategy: "css_fallback", selector: ".fm-custom-widget > button" },
  ];

  const actions: readonly UiActionSpec[] = [
    { kind: "click", target: locators[0]!, modifiers: ["ControlOrMeta"] },
    { kind: "double_click", target: locators[1]! },
    { kind: "hover", target: locators[2]! },
    { kind: "press_key", key: "Escape" },
    { kind: "fill_text", target: locators[5]!, value: "Waveguide" },
    { kind: "numeric_draft_typing", target: locators[5]!, partial: "86" },
    { kind: "numeric_commit", target: locators[5]!, value: "860e3", commit_via: "blur" },
    { kind: "inspector_apply", target: locators[3]!, assert_dom_root_preserved: true },
    { kind: "codemirror_set", slot: "script-editor", text: "import fullmag as fm\n" },
    { kind: "codemirror_set_doc", slot: "script-editor", text: "import fullmag as fm\n" },
    { kind: "codemirror_replace_range", slot: "script-editor", from: 0, to: 6, insert: "import" },
    { kind: "select_option", target: locators[3]!, option_label: "FEM CPU" },
    { kind: "toggle_switch", target: locators[3]!, expected_checked: true },
    { kind: "file_upload", target: locators[3]!, fixture_path: "fixtures/sample.fms" },
    {
      kind: "viewport3d_pick",
      uv: [0.5, 0.5],
      camera_pose: {
        position: [0, -100, 60],
        target: [0, 0, 0],
        up: [0, 0, 1],
        zoom: 1,
        projection: "perspective",
      },
      expected_selected_names: ["Box 1"],
    },
    {
      kind: "viewport3d_orbit",
      camera_pose: {
        position: [20, -80, 50],
        target: [0, 0, 0],
        up: [0, 0, 1],
      },
    },
  ];

  const barriers: readonly StageBarrierSpec[] = [
    { kind: "scene_revision_advance", min_delta: 1, timeout_ms: 10000 },
    { kind: "mesh_build_completed", timeout_ms: 60000 },
    { kind: "simulation_run_completed", timeout_ms: 120000 },
    { kind: "field_revision_rendered", min_frames: 2 },
    { kind: "workspace_state_settled", resource: "selection" },
    { kind: "project_lifecycle_state", expect_no_session: true },
  ];

  const okRes = validateUiStagesManifest({
    scenario_id: "all-ui-primitives",
    mode: "ui",
    ui_scope: "interface_and_solver",
    ui_stages: [
      {
        stage_id: "stage_all",
        title: "Exercise all locators, actions, and 6 barriers",
        setup_actions: actions,
        seal_action: { kind: "noop_seal", reason: "manual_rail_seal" },
        barriers,
        assertions: [{ kind: "dom_visible", target: locators[6]!, expected: true }],
        guardian_checkpoint: "none",
      },
    ],
  });
  assert.equal(okRes.ok, true, JSON.stringify(okRes.errors));
});

test("rejects duplicate stage_ids, unknown barrier kinds, invalid locators, bad viewports/themes, and missing full_matrix_stages refs", () => {
  const badRes = validateUiStagesManifest({
    scenario_id: "invalid-ui-stages",
    mode: "ui",
    ui_scope: "interface_only",
    webgl_profile: "software_canvas_2d" as unknown as WebGlProfile,
    ui_guardian_policy: {
      full_matrix_stages: ["stage_1", "non_existent_stage"],
      viewports: ["1440x900", "199x900", "1440x180", "1440X900", "invalid"],
      themes: ["dark", "sepia" as unknown as "light"],
    },
    ui_stages: [
      {
        stage_id: "stage_1",
        title: "First stage",
        setup_actions: [],
        seal_action: {
          kind: "click",
          target: { strategy: "unknown_strategy" } as unknown as SemanticTargetLocator,
        },
        barriers: [{ kind: "wait_for_timeout", ms: 500 } as unknown as StageBarrierSpec],
        assertions: [],
        guardian_checkpoint: "turbo" as unknown as "quick",
      },
      {
        stage_id: "stage_1",
        title: "Duplicate stage_1",
        setup_actions: [],
        seal_action: {
          kind: "click",
          target: { strategy: "action_id", action_id: "simulation.run" },
        },
        barriers: [],
        assertions: [],
        guardian_checkpoint: "quick",
      },
    ],
  });

  assert.equal(badRes.ok, false);
  const fields = badRes.errors.map((e) => `${e.field}:${e.code}`);
  assert.ok(badRes.errors.some((e) => e.field === "webgl_profile"), JSON.stringify(fields));
  assert.ok(
    badRes.errors.some((e) => e.code === "UNKNOWN_STAGE_BARRIER_KIND"),
    JSON.stringify(fields),
  );
  assert.ok(
    badRes.errors.some((e) => e.code === "INVALID_LOCATOR_STRATEGY"),
    JSON.stringify(fields),
  );
  assert.ok(
    badRes.errors.some((e) => e.code === "INVALID_GUARDIAN_CHECKPOINT"),
    JSON.stringify(fields),
  );
  assert.ok(badRes.errors.some((e) => e.code === "DUPLICATE_STAGE_ID"), JSON.stringify(fields));
  assert.ok(
    badRes.errors.filter((e) => e.code === "INVALID_GUARDIAN_VIEWPORT").length === 4,
    JSON.stringify(fields),
  );
  assert.ok(badRes.errors.some((e) => e.code === "INVALID_GUARDIAN_THEME"), JSON.stringify(fields));
  assert.ok(
    badRes.errors.some((e) => e.code === "UNKNOWN_FULL_MATRIX_STAGE_REF"),
    JSON.stringify(fields),
  );
});

test("exposes GuardianReport contract and declares v4 UI properties in scenario-v1.schema.json", () => {
  const sampleReport: GuardianReport = {
    schema_version: "fullmagvalid/guardian-report-v1",
    stage_id: "stage_1",
    mode: "quick",
    status: "warning",
    failed_count: 0,
    warning_count: 1,
    findings: [
      {
        engine: "contrast_glass",
        code: "CONTRAST_GLASS_MARGINAL",
        severity: "warning",
        viewport: "1440x900",
        theme: "dark",
        stage_id: "stage_1",
        selector: "#fm-inspector .fm-glass-label",
        bounding_box: { x: 1140, y: 120, width: 180, height: 20 },
        measured_value: 4.12,
        threshold_value: 4.5,
        message: "Marginal glass contrast over bright WebGL region",
        screenshot_annotation_id: "ann_1",
      },
    ],
    matrix: [
      {
        stage_id: "stage_1",
        viewport: "1440x900",
        theme: "dark",
        status: "warning",
        findings_count: 1,
        failed_count: 0,
        warning_count: 1,
        annotated_screenshot_path: "guardian-stage_1-1440x900-dark.png",
      },
    ],
  };
  assert.equal(sampleReport.findings[0]?.engine, "contrast_glass");

  const schemaPath = path.resolve(__dirname, "../scenario-v1.schema.json");
  const schema = JSON.parse(readFileSync(schemaPath, "utf8")) as {
    properties: Record<string, unknown>;
    $defs: Record<string, unknown>;
  };
  for (const prop of [
    "webgl_profile",
    "ui_seed",
    "ui_stages",
    "ui_guardian_policy",
    "functional_verdict",
    "visual_hygiene",
  ]) {
    assert.ok(prop in schema.properties, `Missing '${prop}' in scenario-v1.schema.json properties`);
  }
  for (const defName of [
    "uiSeed",
    "semanticTargetLocator",
    "uiAction",
    "stageBarrier",
    "uiStage",
    "uiGuardianPolicy",
  ]) {
    assert.ok(defName in schema.$defs, `Missing '${defName}' in scenario-v1.schema.json $defs`);
  }
});

test("validateScenarioManifest synthesizes steps from non-empty ui_stages even when explicit steps: [] is provided", () => {
  const res = validateScenarioManifest({
    schema_version: "testlab/v1",
    scenario_id: "ui-empty-steps-array",
    title: "UI Empty Steps Array Synthesis",
    mode: "ui",
    ui_scope: "interface_only",
    steps: [],
    assertions: [],
    ui_stages: [
      {
        stage_id: "stage_1",
        title: "Open command search",
        setup_actions: [],
        seal_action: {
          kind: "click",
          target: { strategy: "aria_role", role: "button", name: "Command search" },
        },
        barriers: [],
        assertions: [],
        guardian_checkpoint: "quick",
      },
    ],
  });
  assert.equal(res.ok, true, JSON.stringify(res.errors));
  assert.deepEqual(res.manifest?.steps, [
    { step_id: "stage_1", action: "Open command search" },
  ]);
});
