import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import { registerHooks } from "node:module";
import test from "node:test";
import { fileURLToPath, pathToFileURL } from "node:url";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import ts from "typescript";

import type { RecorderSessionSnapshot } from "../../../workers/playwright/src/recorder/protocol.ts";

// Enable JSX (.tsx) transpilation and Bundler-style extensionless relative imports under `node --test`
registerHooks({
  resolve(specifier, context, nextResolve) {
    if (
      (specifier.startsWith("./") || specifier.startsWith("../")) &&
      context.parentURL &&
      !/\.[a-z0-9]+$/i.test(specifier)
    ) {
      const parentPath = fileURLToPath(context.parentURL);
      for (const ext of [".ts", ".tsx"]) {
        const candidateUrl = new URL(`${specifier}${ext}`, pathToFileURL(parentPath));
        if (existsSync(fileURLToPath(candidateUrl))) {
          return { url: candidateUrl.href, shortCircuit: true };
        }
      }
    }
    return nextResolve(specifier, context);
  },
  load(url, context, nextLoad) {
    if (url.endsWith(".tsx")) {
      const source = readFileSync(fileURLToPath(url), "utf8");
      const transpiled = ts.transpileModule(source, {
        fileName: fileURLToPath(url),
        compilerOptions: {
          target: ts.ScriptTarget.ES2022,
          module: ts.ModuleKind.ESNext,
          jsx: ts.JsxEmit.ReactJSX,
        },
      });
      return {
        format: "module",
        source: transpiled.outputText,
        shortCircuit: true,
      };
    }
    return nextLoad(url, context);
  },
});

const {
  computeRemoteCanvasViewportPoint,
  encodeRemoteModifierMask,
  RemoteRecorderCanvas,
  resolveVirtualKeyCode,
  shouldInterceptModifierPointerEvent,
} = await import("../src/components/RemoteRecorderCanvas.tsx");
const { StageRecorderRail } = await import("../src/components/StageRecorderRail.tsx");
const {
  buildModeACliRecordCommand,
  extractGuardianHeatmapArtifacts,
  findGuardianReportArtifact,
  nextScreencastFrameEnvelope,
  UiStageStudioTab,
} = await import("../src/components/UiStageStudioTab.tsx");
const { shouldResetQueueScroll } = await import("../src/components/QueueView.tsx");
const { FreshnessBadge } = await import("../src/components/FreshnessBadge.tsx");
const { NumericDraftInput } = await import("../src/components/NumericDraftInput.tsx");
const {
  createLanguageExtension,
  detectEditorLanguageForPath,
  shouldEnableFullmagPythonDsl,
} = await import("../src/editor/cmLanguages.ts");

test("cmLanguages selects typescript for .spec.ts/.ts and disables Python fm.* DSL completions (B-03)", async () => {
  assert.equal(detectEditorLanguageForPath("scenario.spec.ts"), "typescript");
  assert.equal(detectEditorLanguageForPath("tests/ui/control-room.ts"), "typescript");
  assert.equal(detectEditorLanguageForPath("StageView.tsx"), "tsx");
  assert.equal(detectEditorLanguageForPath("scenario.py"), "python");
  assert.equal(detectEditorLanguageForPath("fixtures/auto_seed.py"), "python");
  assert.equal(detectEditorLanguageForPath("reference.mx3"), "mx3");
  assert.equal(detectEditorLanguageForPath("scenario.yaml"), "yaml");
  assert.equal(detectEditorLanguageForPath("scenario.yml"), "yaml");

  assert.equal(shouldEnableFullmagPythonDsl("scenario.spec.ts"), false);
  assert.equal(shouldEnableFullmagPythonDsl("typescript"), false);
  assert.equal(shouldEnableFullmagPythonDsl("tsx"), false);
  assert.equal(shouldEnableFullmagPythonDsl("yaml"), false);
  assert.equal(shouldEnableFullmagPythonDsl("mx3"), false);
  assert.equal(shouldEnableFullmagPythonDsl("reference.mx3"), false);
  assert.equal(shouldEnableFullmagPythonDsl("scenario.yaml"), false);
  assert.equal(shouldEnableFullmagPythonDsl("scenario.py"), true);
  assert.equal(shouldEnableFullmagPythonDsl("fixtures/auto_seed.py"), true);
  assert.equal(shouldEnableFullmagPythonDsl("python"), true);

  const tsExt = await createLanguageExtension("typescript");
  assert.ok(tsExt, "Expected @codemirror/lang-javascript TypeScript extension");

  const editorSrc = readFileSync(
    new URL("../src/components/FullmagCodeEditor.tsx", import.meta.url),
    "utf8",
  );
  assert.ok(
    editorSrc.includes("shouldEnableFullmagPythonDsl"),
    "FullmagCodeEditor.tsx must gate createFullmagDslExtension() on shouldEnableFullmagPythonDsl",
  );
});

test("StageRecorderRail renders Polish Phase 0 Auto-Seed status, modifier/tracking switches, ModelDriftGuard alert, and Guardian visual_hygiene badges", () => {
  const dirtyPrepSnapshot: RecorderSessionSnapshot = {
    protocolVersion: "fullmagvalid/recorder-wire-v1",
    status: "dirty_prep",
    sealModifier: "ctrl",
    backgroundTracking: "track",
    autoSeedCaptured: false,
    uiSeed: null,
    stages: [],
    pendingSetupActions: [],
    unresolvedExplorationDrift: false,
    driftAlert: null,
    latestGuardianReports: {},
    generatedFixturePaths: [],
  };

  const phase0Html = renderToStaticMarkup(
    React.createElement(StageRecorderRail, {
      snapshot: dirtyPrepSnapshot,
      onCommand: () => {},
    }),
  );
  assert.match(phase0Html, /Stage 0 \(Auto-Seed\)/);
  assert.match(phase0Html, /Przygotowanie sceny \(na brudno\)/);
  assert.match(phase0Html, /Ctrl\+Klik/);
  assert.match(phase0Html, /Alt\+Klik/);
  assert.match(phase0Html, /Tło: Śledź/);
  assert.match(phase0Html, /Eksploracja \(ignoruj\)/);
  assert.match(phase0Html, /\+ Zamknij etap teraz/);

  const activeDriftSnapshot: RecorderSessionSnapshot = {
    protocolVersion: "fullmagvalid/recorder-wire-v1",
    status: "recording",
    sealModifier: "alt",
    backgroundTracking: "ignore_explore",
    autoSeedCaptured: true,
    uiSeed: {
      kind: "fms_archive",
      archive_path: "fixtures/auto_seed.fms",
      restore_mode: "resume",
      workspace_state_path: "fixtures/auto_seed.workspace.json",
    },
    stages: [
      {
        stage_id: "stage_1",
        title: "Zatwierdzenie Ms w Inspectorze",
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
        assertions: [],
        guardian_checkpoint: "quick",
      },
      {
        stage_id: "stage_2",
        title: "Klik z ostrzeżeniem CSS fallback",
        setup_actions: [],
        seal_action: {
          kind: "click",
          target: { strategy: "css_fallback", selector: "div.panel > button:nth-child(2)" },
        },
        barriers: [],
        assertions: [],
        guardian_checkpoint: "full_matrix",
      },
    ],
    pendingSetupActions: [
      {
        kind: "click",
        target: { strategy: "action_id", action_id: "simulation.run" },
      },
    ],
    unresolvedExplorationDrift: true,
    driftAlert: {
      baselineSceneRevision: 3,
      observedSceneRevision: 4,
      hasActiveCheckpoint: true,
      detectedAtIso: "2026-12-13T18:00:00.000Z",
    },
    latestGuardianReports: {
      stage_1: {
        status: "warning",
        visual_hygiene: "warning",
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
            selector: ".fm-inspector",
            message: "Marginal glass contrast",
          },
        ],
        matrix: [
          {
            stage_id: "stage_1",
            viewport: "1440x900",
            theme: "dark",
            reduced_transparency: false,
            status: "warning",
            findings_count: 1,
            failed_count: 0,
            warning_count: 1,
          },
        ],
      },
      stage_2: {
        status: "clean",
        visual_hygiene: "clean",
        failed_count: 0,
        warning_count: 0,
        findings: [],
        matrix: [
          {
            stage_id: "stage_2",
            viewport: "1440x900",
            theme: "dark",
            reduced_transparency: false,
            status: "clean",
            findings_count: 0,
            failed_count: 0,
            warning_count: 0,
          },
        ],
      },
    },
    generatedFixturePaths: ["fixtures/auto_seed.fms", "fixtures/auto_seed.workspace.json"],
  };

  const driftHtml = renderToStaticMarkup(
    React.createElement(StageRecorderRail, {
      snapshot: activeDriftSnapshot,
      onCommand: () => {},
    }),
  );
  assert.match(driftHtml, /Dołącz tę zmianę do akcji tła/);
  assert.match(driftHtml, /Cofnij zmianę w sesji/);
  assert.match(driftHtml, /Zatwierdzenie Ms w Inspectorze/);
  assert.match(driftHtml, /Ostrzeżenie wizualne/);
  assert.match(driftHtml, /auto_seed\.fms/);
  assert.match(driftHtml, /css_fallback/i);
});

test("RemoteRecorderCanvas scales coordinates to 1440x900, encodes modifier mask, and intercepts modifier clicks", () => {
  const pt = computeRemoteCanvasViewportPoint(
    360,
    225,
    { left: 0, top: 0, width: 720, height: 450 },
    1440,
    900,
  );
  assert.deepEqual(pt, { x: 720, y: 450 });

  const clamped = computeRemoteCanvasViewportPoint(
    -50,
    9999,
    { left: 10, top: 20, width: 720, height: 450 },
    1440,
    900,
  );
  assert.deepEqual(clamped, { x: 0, y: 900 });

  assert.equal(
    encodeRemoteModifierMask({ altKey: true, ctrlKey: true, metaKey: false, shiftKey: true }),
    1 + 2 + 8,
  );
  assert.equal(
    shouldInterceptModifierPointerEvent({ ctrlKey: true, metaKey: false, altKey: false }),
    true,
  );
  assert.equal(
    shouldInterceptModifierPointerEvent({ ctrlKey: false, metaKey: false, altKey: true }),
    true,
  );
  assert.equal(
    shouldInterceptModifierPointerEvent({ ctrlKey: false, metaKey: true, altKey: false }),
    true,
  );
  assert.equal(
    shouldInterceptModifierPointerEvent({ ctrlKey: false, metaKey: false, altKey: false }),
    false,
  );

  const canvasHtml = renderToStaticMarkup(
    React.createElement(RemoteRecorderCanvas, {
      frameBase64Jpeg: null,
      connected: false,
      remoteWidth: 1440,
      remoteHeight: 900,
      onSendInput: () => {},
      onAckFrame: () => {},
    }),
  );
  assert.match(canvasHtml, /1440/);
  assert.match(canvasHtml, /canvas/);
});

test("UiStageStudioTab mounts for mode==='ui' without .mx3/numeric.close physics widgets and exposes Mode B, Mode A CLI, stage list, and Guardian PNG heatmaps (B-03)", () => {
  assert.equal(
    buildModeACliRecordCommand("control-room-smoke", "https://valid.fullmag.mzelent.pl:8443"),
    "npx testlab ui record control-room-smoke --hub https://valid.fullmag.mzelent.pl:8443",
  );

  const heatmaps = extractGuardianHeatmapArtifacts([
    {
      artifact_id: "art_1",
      attempt_id: "att_1",
      relative_path: "trace.zip",
      content_type: "application/zip",
      size_bytes: 1024,
      sha256: "a".repeat(64),
      producer: "worker",
      created_at: "2026-12-13T18:00:00.000Z",
    },
    {
      artifact_id: "art_2",
      attempt_id: "att_1",
      relative_path: "guardian/guardian-stage_2-1440x900-dark.png",
      content_type: "image/png",
      size_bytes: 4096,
      sha256: "b".repeat(64),
      producer: "worker",
      created_at: "2026-12-13T18:00:01.000Z",
    },
  ]);
  assert.equal(heatmaps.length, 1);
  assert.equal(heatmaps[0]!.relative_path, "guardian/guardian-stage_2-1440x900-dark.png");

  const fakeScenario: any = {
    scenario_id: "control-room-ui-smoke",
    title: "Control Room UI Smoke",
    goal: "Verify Control Room UI stages",
    author: "alice",
    mode: "ui",
    ui_scope: "interface_and_solver",
    status: "active",
    catalog_tier: "pr_gate",
    active_version_id: "control-room-ui-smoke@v1",
    latest_version_id: "control-room-ui-smoke@v1",
    latest_version_number: 1,
    test_level: "ui_e2e",
    purposes: ["regression"],
    product_area: "control_room",
    evidence_tier: "runtime_solver",
    execution_adapter: "playwright_ui",
    requested_lane: "fem_cpu",
    repo_suite_key: null,
    watch_paths: ["apps/control-room/**"],
    catalog_managed: false,
    created_at: "2026-12-13T18:00:00.000Z",
    updated_at: "2026-12-13T18:00:00.000Z",
    versions: [],
    latest_version: {
      version_id: "control-room-ui-smoke@v1",
      scenario_id: "control-room-ui-smoke",
      version_number: 1,
      schema_version: "testlab/v1",
      mode: "ui",
      ui_scope: "interface_and_solver",
      entrypoint: "scenario.spec.ts",
      target: "fullmag-control-room",
      profile: "fullmag-chromium",
      timeout_s: 180,
      goal: "Verify Control Room UI stages",
      webgl_profile: "swiftshader",
      ui_seed: {
        kind: "python_script",
        script_path: "fixtures/auto_seed.py",
        workspace_state_path: "fixtures/auto_seed.workspace.json",
      },
      ui_stages: [
        {
          stage_id: "stage_1",
          title: "Wybór falowodu i zatwierdzenie Ms w Inspectorze",
          setup_actions: [],
          seal_action: {
            kind: "click",
            target: { strategy: "action_id", action_id: "simulation.run" },
          },
          barriers: [{ kind: "simulation_run_completed", timeout_ms: 180000 }],
          assertions: [],
          guardian_checkpoint: "full_matrix",
        },
      ],
      manifest: {
        schema_version: "testlab/v1",
        scenario_id: "control-room-ui-smoke",
        title: "Control Room UI Smoke",
        goal: "Verify Control Room UI stages",
        mode: "ui",
        ui_scope: "interface_and_solver",
        entrypoint: "scenario.spec.ts",
        target: "fullmag-control-room",
        profile: "fullmag-chromium",
        timeout_s: 180,
        webgl_profile: "swiftshader",
        ui_seed: {
          kind: "python_script",
          script_path: "fixtures/auto_seed.py",
          workspace_state_path: "fixtures/auto_seed.workspace.json",
        },
        ui_stages: [
          {
            stage_id: "stage_1",
            title: "Wybór falowodu i zatwierdzenie Ms w Inspectorze",
            setup_actions: [],
            seal_action: {
              kind: "click",
              target: { strategy: "action_id", action_id: "simulation.run" },
            },
            barriers: [{ kind: "simulation_run_completed", timeout_ms: 180000 }],
            assertions: [],
            guardian_checkpoint: "full_matrix",
          },
        ],
        inputs: [],
        steps: [{ step_id: "stage_1", action: "Wybór falowodu i zatwierdzenie Ms w Inspectorze" }],
        assertions: [],
      },
      manifest_yaml: "schema_version: testlab/v1\n",
      layout: {
        directory: "testlab/adapters/fullmag-scenarios/control-room-ui-smoke",
        manifest_path: "testlab/adapters/fullmag-scenarios/control-room-ui-smoke/scenario.yaml",
        entrypoint_path: "testlab/adapters/fullmag-scenarios/control-room-ui-smoke/scenario.spec.ts",
      },
      source_commit: null,
      package_sha256: "c".repeat(64),
      package_files: ["scenario.yaml", "scenario.spec.ts", "fixtures/auto_seed.py"],
      authoring_session_id: null,
      qualification_status: "draft",
      test_level: "ui_e2e",
      purposes: ["regression"],
      product_area: "control_room",
      evidence_tier: "runtime_solver",
      execution_adapter: "playwright_ui",
      requested_lane: "fem_cpu",
      repo_suite_key: null,
      watch_paths: ["apps/control-room/**"],
      created_by: "alice",
      created_at: "2026-12-13T18:00:00.000Z",
    },
  };
  fakeScenario.versions = [fakeScenario.latest_version];

  const studioHtml = renderToStaticMarkup(
    React.createElement(UiStageStudioTab, {
      scenario: fakeScenario,
      version: fakeScenario.latest_version,
      studyRuns: { runs: [], hasMore: false, loading: false, error: null, loadMore: () => {}, reload: () => {} },
      targetCommitSha: "3a754a6cd3dc028b87e8f545dd4eccb2231656fd",
      selectedNodeId: "eos",
      selectedEnvironmentId: "env-fullmag-ui",
      onVersionCreated: () => {},
    }),
  );

  // Must display Mode B & Mode A launch buttons, Stage 0 Auto-Seed, stage_1, and scenario.spec.ts TypeScript editor
  assert.match(studioHtml, /class="tl-definition-workspace"/);
  assert.match(studioHtml, /data-testid="ui-stage-studio-tab"/);
  assert.match(studioHtml, /Nagrywaj tutaj \(Mode B\)/);
  assert.match(studioHtml, /Nagrywaj lokalnie 60 FPS \(Mode A\)/);
  assert.match(studioHtml, /Wybór falowodu i zatwierdzenie Ms w Inspectorze/);
  assert.match(studioHtml, /scenario\.spec\.ts/);
  assert.match(studioHtml, /data-editor-language="typescript"/);
  // Before async readVersionFile hydration completes (initial SSR / unhydrated render),
  // FullmagCodeEditor must stay readOnly so Playwright contenteditable=true waits for hydration.
  assert.match(studioHtml, /tl-cm-shell--readonly/);
  assert.match(studioHtml, /tylko do odczytu/);
  // Must NOT display MuMax3 .mx3 or numeric.close physics widgets
  assert.doesNotMatch(studioHtml, /Parsuj \.mx3/);
  assert.doesNotMatch(studioHtml, /reference\.mx3/);
  assert.doesNotMatch(studioHtml, /numeric\.close/);

  const studioSrc = readFileSync(
    new URL("../src/components/UiStageStudioTab.tsx", import.meta.url),
    "utf8",
  );
  assert.ok(
    studioSrc.includes('data-testid="definition-save-new-version-btn"') &&
      studioSrc.includes("createSubmissionKey") &&
      studioSrc.includes("package_files: extraEdited"),
    "UiStageStudioTab.tsx must align version save button, idempotency key, and package_files with StudyDefinitionTab",
  );

  const definitionCss = readFileSync(
    new URL("../src/styles/definition.css", import.meta.url),
    "utf8",
  );
  assert.ok(
    definitionCss.includes(".tl-definition-workspace .tl-pill") &&
      definitionCss.includes(".tl-definition-workspace .tl-select"),
    "definition.css must wrap .tl-pill and bound .tl-select inside .tl-definition-workspace for 320px viewports",
  );

  // Verify ScenarioCard mounts UiStageStudioTab when scenario.mode === "ui"
  const scenarioCardSrc = readFileSync(
    new URL("../src/components/ScenarioCard.tsx", import.meta.url),
    "utf8",
  );
  assert.ok(
    scenarioCardSrc.includes("UiStageStudioTab") && scenarioCardSrc.includes('scenario.mode === "ui"'),
    "ScenarioCard.tsx must mount UiStageStudioTab whenever scenario.mode === 'ui'",
  );
});

test("Fix Round 1: nextScreencastFrameEnvelope assigns strictly monotonic seq on identical JPEG frames and resolveVirtualKeyCode maps editing keys", () => {
  const f1 = nextScreencastFrameEnvelope(null, "IDENTICAL_JPEG_BASE64");
  const f2 = nextScreencastFrameEnvelope(f1, "IDENTICAL_JPEG_BASE64");
  const f3 = nextScreencastFrameEnvelope(f2, "NEXT_JPEG_BASE64");
  assert.notEqual(f1, f2);
  assert.equal(f1.seq, 1);
  assert.equal(f2.seq, 2);
  assert.equal(f3.seq, 3);
  assert.equal(f1.data, f2.data);

  assert.equal(resolveVirtualKeyCode({ key: "Backspace", code: "Backspace" }), 8);
  assert.equal(resolveVirtualKeyCode({ key: "Tab", code: "Tab" }), 9);
  assert.equal(resolveVirtualKeyCode({ key: "Enter", code: "Enter" }), 13);
  assert.equal(resolveVirtualKeyCode({ key: "Escape", code: "Escape" }), 27);
  assert.equal(resolveVirtualKeyCode({ key: " ", code: "Space" }), 32);
  assert.equal(resolveVirtualKeyCode({ key: "ArrowLeft", code: "ArrowLeft" }), 37);
  assert.equal(resolveVirtualKeyCode({ key: "ArrowUp", code: "ArrowUp" }), 38);
  assert.equal(resolveVirtualKeyCode({ key: "ArrowRight", code: "ArrowRight" }), 39);
  assert.equal(resolveVirtualKeyCode({ key: "ArrowDown", code: "ArrowDown" }), 40);
  assert.equal(resolveVirtualKeyCode({ key: "Delete", code: "Delete" }), 46);
  assert.equal(resolveVirtualKeyCode({ key: "z", code: "KeyZ" }), 90);
  assert.equal(resolveVirtualKeyCode({ key: "7", code: "Digit7" }), 55);
  assert.equal(resolveVirtualKeyCode({ key: "Unidentified", code: "", keyCode: 190 }), 190);
});

test("Final Fix Wave (Minor #1, #2, #5 & Guardian report matcher): QueueView loadOlder preserves scroll, FreshnessBadge inflects Polish commits, RunPipelineView omits duplicate arrow, and NumericDraftInput guards disabled/readOnly", () => {
  // 1. Minor #1: shouldResetQueueScroll returns false when loadOlder advances page number with appendingOlder=true
  const page1 = {
    search: "",
    mode: undefined,
    number: 1,
    selectedRunId: null,
    appendingOlder: false,
  };
  assert.equal(shouldResetQueueScroll(null, page1), false);
  assert.equal(
    shouldResetQueueScroll(page1, { ...page1, number: 2, appendingOlder: true }),
    false,
    "loadOlder appending runs must not reset scrollTop = 0",
  );
  assert.equal(
    shouldResetQueueScroll(page1, { ...page1, number: 2, appendingOlder: false }),
    true,
    "Pager page replacement must reset scrollTop = 0",
  );
  assert.equal(
    shouldResetQueueScroll(
      { ...page1, number: 2, appendingOlder: true },
      { ...page1, search: "vortex", number: 1, appendingOlder: false },
    ),
    true,
  );

  // 2. Minor #2: FreshnessBadge Polish pluralization & RunPipelineView single back arrow
  const makeFreshness = (behind: number) =>
    ({
      status: "stale_unrelated",
      ref_name: "master",
      remote_head_sha: "1".repeat(40),
      last_verified_sha: "2".repeat(40),
      commits_behind: behind,
      age_hours: 2,
      impacting_files: [],
      scenario_version_changed: false,
      reason: null,
    }) as any;

  assert.match(
    renderToStaticMarkup(React.createElement(FreshnessBadge, { freshness: makeFreshness(1), variant: "banner" })),
    /\+1 commit</,
  );
  assert.match(
    renderToStaticMarkup(React.createElement(FreshnessBadge, { freshness: makeFreshness(3), variant: "banner" })),
    /\+3 commity</,
  );
  assert.match(
    renderToStaticMarkup(React.createElement(FreshnessBadge, { freshness: makeFreshness(5), variant: "banner" })),
    /\+5 commitów</,
  );

  const pipelineSrc = readFileSync(
    new URL("../src/components/RunPipelineView.tsx", import.meta.url),
    "utf8",
  );
  assert.equal(pipelineSrc.includes("← Wróć do badania"), false);
  assert.equal(pipelineSrc.includes("<span>Wróć do badania</span>"), true);

  // 3. Minor #5: NumericDraftInput renders disabled/readOnly and guards commitCurrent/revertCurrent
  const numericSrc = readFileSync(
    new URL("../src/components/NumericDraftInput.tsx", import.meta.url),
    "utf8",
  );
  const guardMatches = numericSrc.match(/if \(disabled \|\| readOnly\) return;/g) ?? [];
  assert.equal(
    guardMatches.length,
    2,
    "Both commitCurrent and revertCurrent in NumericDraftInput must guard disabled || readOnly",
  );
  const roMarkup = renderToStaticMarkup(
    React.createElement(NumericDraftInput, {
      value: 42,
      readOnly: true,
      onCommit: () => {},
    }),
  );
  assert.match(roMarkup, /readOnly=""/i);

  // 4. findGuardianReportArtifact matches both root and guardian/guardian-report.json
  const foundNested = findGuardianReportArtifact([
    {
      artifact_id: "a1",
      attempt_id: "att1",
      relative_path: "guardian/guardian-report.json",
      content_type: "application/json",
      size_bytes: 120,
      sha256: "f".repeat(64),
      producer: "observer",
      created_at: "2026-12-13T20:00:00Z",
    },
  ]);
  assert.equal(foundNested?.relative_path, "guardian/guardian-report.json");
});
