import test from "node:test";
import assert from "node:assert/strict";
import { mkdtempSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import ts from "typescript";

import type { ScenarioManifestV1 } from "@testlab/contracts";
import {
  compileUiStagesToPlaywrightSpec,
  extractCustomSpecBlocks,
} from "../dist/stages/compiler.js";
import * as playwrightPkg from "../dist/index.js";

const baseManifest: any = {
  schema_version: "testlab/v1",
  scenario_id: "cr-inspector",
  title: "CR Inspector",
  goal: "Test Inspector Ms apply",
  mode: "ui",
  ui_scope: "interface_only",
  ui_stages: [
    {
      stage_id: "stage_1",
      title: "Select object",
      setup_actions: [],
      seal_action: {
        kind: "click",
        target: { strategy: "scene_node", label: "Box 1", node_kind: "object" },
      },
      barriers: [{ kind: "workspace_state_settled" }],
      assertions: [],
      guardian_checkpoint: "quick",
    },
    {
      stage_id: "stage_2",
      title: "Apply Ms",
      setup_actions: [],
      seal_action: {
        kind: "inspector_apply",
        target: { strategy: "scoped_testid", scope: "#fm-inspector", testid: "apply" },
      },
      barriers: [{ kind: "scene_revision_advance", min_delta: 1 }],
      assertions: [],
      guardian_checkpoint: "full_matrix",
    },
  ],
};

test("compiler emits byte-deterministic TypeScript without waitForTimeout and preserves @testlab-custom blocks (RF-3)", () => {
  const first = compileUiStagesToPlaywrightSpec(baseManifest);
  const second = compileUiStagesToPlaywrightSpec(baseManifest);
  assert.equal(first.specSource, second.specSource);
  assert.equal(first.specSource.includes("\r"), false);
  assert.equal(first.specSource.includes("waitForTimeout"), false);
  assert.deepEqual(first.preservedBlockIds, []);

  // Idempotent recompilation without edits (Task 12 byte-sync contract)
  const idempotentEmpty = compileUiStagesToPlaywrightSpec(baseManifest, first.specSource);
  assert.equal(idempotentEmpty.specSource, first.specSource);
  assert.deepEqual(idempotentEmpty.preservedBlockIds, []);

  const editedWithCustom = first.specSource.replace(
    "// @testlab-custom-start:stage_2\n    // @testlab-custom-end:stage_2",
    "// @testlab-custom-start:stage_2\n    await expect(page.getByTestId('ms-readout')).toHaveText('860 kA/m');\n    // @testlab-custom-end:stage_2",
  );
  assert.notEqual(editedWithCustom, first.specSource);

  const recompiled = compileUiStagesToPlaywrightSpec(baseManifest, editedWithCustom);
  assert.ok(recompiled.specSource.includes("toHaveText('860 kA/m')"));
  assert.deepEqual(recompiled.preservedBlockIds, ["stage_2"]);

  // Idempotent recompilation with preserved custom blocks
  const recompiledTwice = compileUiStagesToPlaywrightSpec(baseManifest, recompiled.specSource);
  assert.equal(recompiledTwice.specSource, recompiled.specSource);
  assert.deepEqual(recompiledTwice.preservedBlockIds, ["stage_2"]);

  // Removing stage_2 without allowDropCustomBlocks must fail closed!
  const trimmedManifest = { ...baseManifest, ui_stages: [baseManifest.ui_stages[0]] };
  assert.throws(
    () => compileUiStagesToPlaywrightSpec(trimmedManifest, recompiled.specSource),
    /CUSTOM_BLOCK_ORPHANED:stage_2/,
  );

  // Explicit allowDropCustomBlocks: true drops the orphaned custom block cleanly
  const dropped = compileUiStagesToPlaywrightSpec(trimmedManifest, recompiled.specSource, {
    allowDropCustomBlocks: true,
  });
  assert.equal(dropped.specSource.includes("toHaveText('860 kA/m')"), false);
  assert.deepEqual(dropped.preservedBlockIds, []);
});

test("compiler produces identical bytes regardless of object key insertion order or YAML id/name aliases", () => {
  const manifestOrderA: any = {
    schema_version: "testlab/v1",
    scenario_id: "key-order-check",
    title: "Key Order Check",
    mode: "ui",
    ui_seed: {
      kind: "python_script",
      script_path: "fixtures/auto_seed.py",
      workspace_state_path: "fixtures/auto_seed.workspace.json",
    },
    ui_guardian_policy: {
      quick_on_every_stage: true,
      themes: ["dark", "light"],
      viewports: ["1920x1080", "1280x800"],
      fail_on_warning: false,
    },
    ui_stages: [
      {
        stage_id: "stage_1",
        title: "First",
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
          target: { strategy: "scoped_testid", scope: "#fm-inspector", testid: "apply-btn" },
          assert_dom_root_preserved: true,
        },
        barriers: [{ kind: "scene_revision_advance", min_delta: 1, timeout_ms: 15000 }],
        assertions: [
          {
            kind: "dom_text_contains",
            target: { strategy: "scoped_testid", testid: "dirty-badge", scope: "#fm-inspector" },
            absent: true,
          },
        ],
        guardian_checkpoint: "quick",
      },
    ],
  };

  const manifestOrderB: any = {
    ui_stages: [
      {
        guardian_checkpoint: "quick",
        notes: undefined,
        assertions: [
          {
            absent: true,
            target: { scope: "#fm-inspector", testid: "dirty-badge", strategy: "scoped_testid" },
            kind: "dom_text_contains",
          },
        ],
        barriers: [{ timeout_ms: 15000, min_delta: 1, kind: "scene_revision_advance" }],
        seal_action: {
          assert_dom_root_preserved: true,
          target: { testid: "apply-btn", strategy: "scoped_testid", scope: "#fm-inspector" },
          kind: "inspector_apply",
        },
        setup_actions: [
          {
            commit_via: "Enter",
            value: "860e3",
            target: { label: "Ms", strategy: "form_label", scope: "#fm-inspector" },
            kind: "numeric_commit",
          },
        ],
        title: "First",
        stage_id: "stage_1",
      },
    ],
    ui_guardian_policy: {
      fail_on_warning: false,
      viewports: ["1920x1080", "1280x800"],
      themes: ["dark", "light"],
      quick_on_every_stage: true,
    },
    ui_seed: {
      workspace_state_path: "fixtures/auto_seed.workspace.json",
      script_path: "fixtures/auto_seed.py",
      kind: "python_script",
    },
    mode: "ui",
    name: "Key Order Check",
    id: "key-order-check",
    schema_version: "testlab/v1",
  };

  const compiledA = compileUiStagesToPlaywrightSpec(manifestOrderA);
  const compiledB = compileUiStagesToPlaywrightSpec(manifestOrderB);
  assert.equal(compiledA.specSource, compiledB.specSource);
});

test("compiler preserves preamble, stage, and epilogue custom blocks verbatim (including $&, $$, $1, regex, and blank lines) across stage edits, additions, and reordering", () => {
  const initial = compileUiStagesToPlaywrightSpec(baseManifest);

  const preambleBody = [
    "",
    "  const PATTERN = /[1-9]\\d+/;",
    "  const DOLLAR_TOKENS = '$& $$ $1 $` $\\'';",
    `  const TEMPLATE_CHECK = \`value=\${DOLLAR_TOKENS.length}\`;`,
    "  void TEMPLATE_CHECK;",
    "",
  ].join("\n");

  const stage1Body =
    "    // stage_1 custom check with $& and $$\n    await expect(page.locator('main')).toBeVisible();";
  const stage2Body =
    "    await expect(page.getByTestId('mesh-count')).toHaveText(PATTERN);";
  const epilogueBody =
    "  // final assertion in epilogue\n  await expect(page).toHaveURL(/workspace/);";

  let edited = initial.specSource
    .replace(
      "// @testlab-custom-start:preamble\n  // @testlab-custom-end:preamble",
      () => `// @testlab-custom-start:preamble\n${preambleBody}\n  // @testlab-custom-end:preamble`,
    )
    .replace(
      "// @testlab-custom-start:stage_1\n    // @testlab-custom-end:stage_1",
      () => `// @testlab-custom-start:stage_1\n${stage1Body}\n    // @testlab-custom-end:stage_1`,
    )
    .replace(
      "// @testlab-custom-start:stage_2\n    // @testlab-custom-end:stage_2",
      () => `// @testlab-custom-start:stage_2\n${stage2Body}\n    // @testlab-custom-end:stage_2`,
    )
    .replace(
      "// @testlab-custom-start:epilogue\n  // @testlab-custom-end:epilogue",
      () => `// @testlab-custom-start:epilogue\n${epilogueBody}\n  // @testlab-custom-end:epilogue`,
    );

  const stage3 = {
    stage_id: "stage_3",
    title: "Temporary stage without custom code",
    setup_actions: [],
    seal_action: { kind: "noop_seal", reason: "inspect" },
    barriers: [],
    assertions: [],
    guardian_checkpoint: "none" as const,
  };

  // Reorder stage_2 before stage_1, modify stage_1 title, and append stage_3
  const updatedStage1 = { ...baseManifest.ui_stages[0], title: "Select object (renamed)" };
  const reorderedManifest = {
    ...baseManifest,
    ui_stages: [baseManifest.ui_stages[1], updatedStage1, stage3],
  };

  const recompiled = compileUiStagesToPlaywrightSpec(reorderedManifest, edited);
  assert.deepEqual(recompiled.preservedBlockIds, ["preamble", "stage_2", "stage_1", "epilogue"]);

  const extracted = extractCustomSpecBlocks(recompiled.specSource);
  assert.equal(extracted.get("preamble"), preambleBody);
  assert.equal(extracted.get("stage_1"), stage1Body);
  assert.equal(extracted.get("stage_2"), stage2Body);
  assert.equal(extracted.get("stage_3"), "");
  assert.equal(extracted.get("epilogue"), epilogueBody);

  // Removing stage_3 (whose custom block is empty or whitespace-only) must NOT throw CUSTOM_BLOCK_ORPHANED
  const withWhitespaceStage3 = recompiled.specSource.replace(
    "// @testlab-custom-start:stage_3\n    // @testlab-custom-end:stage_3",
    "// @testlab-custom-start:stage_3\n      \n    // @testlab-custom-end:stage_3",
  );
  const withoutStage3Manifest = {
    ...reorderedManifest,
    ui_stages: [baseManifest.ui_stages[1], updatedStage1],
  };
  const afterDropEmpty = compileUiStagesToPlaywrightSpec(
    withoutStage3Manifest,
    withWhitespaceStage3,
  );
  assert.deepEqual(afterDropEmpty.preservedBlockIds, [
    "preamble",
    "stage_2",
    "stage_1",
    "epilogue",
  ]);
});

test("extractCustomSpecBlocks normalizes CRLF and fails closed on unclosed, stray, mismatched, nested, duplicate, or malformed markers", () => {
  const crlfSpec = [
    "  // @testlab-custom-start:preamble",
    "  const X = 1;",
    "  // @testlab-custom-end:preamble",
    "    // @testlab-custom-start:stage_1",
    "    // @testlab-custom-end:stage_1",
  ].join("\r\n");

  const blocks = extractCustomSpecBlocks(crlfSpec);
  assert.equal(blocks.get("preamble"), "  const X = 1;");
  assert.equal(blocks.get("stage_1"), "");

  // Unclosed start marker
  assert.throws(
    () => extractCustomSpecBlocks("// @testlab-custom-start:stage_1\nconst x = 1;\n"),
    /CUSTOM_BLOCK_MALFORMED/,
  );

  // Stray end marker
  assert.throws(
    () => extractCustomSpecBlocks("const x = 1;\n// @testlab-custom-end:stage_1\n"),
    /CUSTOM_BLOCK_MALFORMED/,
  );

  // Mismatched start/end IDs
  assert.throws(
    () =>
      extractCustomSpecBlocks(
        "// @testlab-custom-start:stage_1\nconst x = 1;\n// @testlab-custom-end:stage_2\n",
      ),
    /CUSTOM_BLOCK_MALFORMED/,
  );

  // Nested start markers
  assert.throws(
    () =>
      extractCustomSpecBlocks(
        "// @testlab-custom-start:stage_1\n// @testlab-custom-start:stage_2\n// @testlab-custom-end:stage_2\n// @testlab-custom-end:stage_1\n",
      ),
    /CUSTOM_BLOCK_MALFORMED/,
  );

  // Duplicate block IDs
  assert.throws(
    () =>
      extractCustomSpecBlocks(
        "// @testlab-custom-start:stage_1\n// @testlab-custom-end:stage_1\n// @testlab-custom-start:stage_1\n// @testlab-custom-end:stage_1\n",
      ),
    /CUSTOM_BLOCK_MALFORMED/,
  );

  // Missing block ID or inline code on marker line
  assert.throws(
    () => extractCustomSpecBlocks("// @testlab-custom-start:\n// @testlab-custom-end:\n"),
    /CUSTOM_BLOCK_MALFORMED/,
  );
  assert.throws(
    () =>
      extractCustomSpecBlocks(
        "const a = 1; // @testlab-custom-start:stage_1\n// @testlab-custom-end:stage_1\n",
      ),
    /CUSTOM_BLOCK_MALFORMED/,
  );
});

test("compiler resolves GuardianSuite checkpoints across stage.guardian_checkpoint, quick_on_every_stage, and full_matrix_stages", () => {
  const noGuardianManifest: any = {
    ...baseManifest,
    ui_stages: [
      {
        ...baseManifest.ui_stages[0],
        stage_id: "stage_none",
        guardian_checkpoint: "none",
      },
    ],
  };
  const compiledNone = compileUiStagesToPlaywrightSpec(noGuardianManifest);
  assert.equal(compiledNone.specSource.includes("GuardianSuite.run("), false);

  const promotedByPolicyManifest: any = {
    ...baseManifest,
    ui_guardian_policy: {
      quick_on_every_stage: true,
      full_matrix_stages: ["stage_promoted_matrix"],
    },
    ui_stages: [
      {
        ...baseManifest.ui_stages[0],
        stage_id: "stage_promoted_quick",
        guardian_checkpoint: "none",
      },
      {
        ...baseManifest.ui_stages[1],
        stage_id: "stage_promoted_matrix",
        guardian_checkpoint: "quick",
      },
    ],
  };
  const compiledPromoted = compileUiStagesToPlaywrightSpec(promotedByPolicyManifest);
  assert.ok(
    compiledPromoted.specSource.includes('mode: "quick"') &&
      compiledPromoted.specSource.includes('stageId: "stage_promoted_quick"'),
  );
  assert.ok(
    compiledPromoted.specSource.includes('mode: "full_matrix"') &&
      compiledPromoted.specSource.includes('stageId: "stage_promoted_matrix"'),
  );
});

test("generated scenario.spec.ts re-exports from @testlab/playwright, imports exclusively @playwright/test and @testlab/playwright, and passes strict TypeScript typecheck", () => {
  assert.equal(typeof playwrightPkg.compileUiStagesToPlaywrightSpec, "function");
  assert.equal(typeof playwrightPkg.extractCustomSpecBlocks, "function");

  const richManifest: ScenarioManifestV1 = {
    schema_version: "testlab/v1",
    scenario_id: "control-room-workspace-e2e",
    title: "Control Room Workspace E2E",
    goal: "Verify strict TypeScript compilation of generated scenario.spec.ts",
    mode: "ui",
    ui_scope: "interface_and_solver",
    entrypoint: "scenario.spec.ts",
    target: "fullmag-control-room",
    profile: "fullmag-chromium",
    timeout_s: 240,
    webgl_profile: "swiftshader",
    ui_seed: {
      kind: "python_script",
      script_path: "fixtures/auto_seed.py",
      workspace_state_path: "fixtures/auto_seed.workspace.json",
    },
    ui_guardian_policy: {
      quick_on_every_stage: true,
      full_matrix_stages: ["stage_2"],
      viewports: ["1920x1080", "1440x900"],
      themes: ["dark", "light"],
      check_reduced_transparency: true,
      fail_on_warning: true,
      expected_console_errors: ["ResizeObserver loop"],
      expected_http_errors: [
        { method: "GET", path_pattern: "/v2/sessions/current/optional/*", status: 404, max_count: 1 },
      ],
    },
    inputs: [],
    steps: [{ step_id: "stage_1", action: "Pick and apply" }],
    assertions: [],
    ui_stages: [
      {
        stage_id: "stage_1",
        title: "Pick 3D waveguide and commit Ms",
        setup_actions: [
          {
            kind: "viewport3d_pick",
            uv: [0.42, 0.58],
            camera_pose: {
              position: [0, -10, 6],
              target: [0, 0, 0],
              up: [0, 0, 1],
              zoom: 1.2,
              projection: "perspective",
            },
            expected_selected_names: ["Waveguide"],
          },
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
            kind: "viewport_3d_healthy",
            min_pixel_entropy_bits: 0.35,
          },
        ],
        guardian_checkpoint: "quick",
      },
      {
        stage_id: "stage_2",
        title: "Run simulation and check chart",
        setup_actions: [],
        seal_action: {
          kind: "click",
          target: { strategy: "action_id", action_id: "simulation.run" },
        },
        barriers: [
          { kind: "simulation_run_completed", timeout_ms: 120_000 },
          { kind: "field_revision_rendered", min_frames: 2 },
        ],
        assertions: [
          {
            kind: "echarts_non_empty",
            target: { strategy: "scoped_testid", testid: "analysis-energy-chart" },
          },
        ],
        guardian_checkpoint: "full_matrix",
      },
    ],
  };

  const minimalCompiled = compileUiStagesToPlaywrightSpec(baseManifest);
  const minimalWithCustom = compileUiStagesToPlaywrightSpec(
    baseManifest,
    minimalCompiled.specSource.replace(
      "// @testlab-custom-start:stage_2\n    // @testlab-custom-end:stage_2",
      "// @testlab-custom-start:stage_2\n    await expect(page.getByTestId('ms-readout')).toHaveText('860 kA/m');\n    // @testlab-custom-end:stage_2",
    ),
  );
  const richCompiled = compileUiStagesToPlaywrightSpec(richManifest);

  for (const candidateSource of [minimalWithCustom.specSource, richCompiled.specSource]) {
    // Verify Spec §3.5 rule 1: imports exclusively from @playwright/test and @testlab/playwright
    const importSpecifiers = Array.from(
      candidateSource.matchAll(/^\s*import\s+[\s\S]*?\s+from\s+["']([^"']+)["'];/gm),
      (m) => m[1],
    );
    assert.ok(importSpecifiers.length >= 2);
    for (const spec of importSpecifiers) {
      assert.ok(
        spec === "@playwright/test" || spec === "@testlab/playwright",
        `Unexpected import specifier '${String(spec)}' in compiled scenario.spec.ts`,
      );
    }
  }

  // Typecheck both generated specs with the real TypeScript compiler under strict + NodeNext
  const testlabRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../../..");
  const tempDir = mkdtempSync(path.join(tmpdir(), "fmv-stage-compiler-tsc-"));
  try {
    symlinkSync(
      path.join(testlabRoot, "node_modules"),
      path.join(tempDir, "node_modules"),
      "dir",
    );
    writeFileSync(
      path.join(tempDir, "package.json"),
      JSON.stringify({ name: "tmp-spec-check", private: true, type: "module" }),
      "utf8",
    );
    const minimalSpecPath = path.join(tempDir, "minimal.spec.ts");
    const richSpecPath = path.join(tempDir, "rich.spec.ts");
    writeFileSync(minimalSpecPath, minimalWithCustom.specSource, "utf8");
    writeFileSync(richSpecPath, richCompiled.specSource, "utf8");

    const compilerOptions: ts.CompilerOptions = {
      target: ts.ScriptTarget.ES2022,
      module: ts.ModuleKind.NodeNext,
      moduleResolution: ts.ModuleResolutionKind.NodeNext,
      strict: true,
      noUncheckedIndexedAccess: true,
      skipLibCheck: true,
      noEmit: true,
      types: [],
    };

    const program = ts.createProgram([minimalSpecPath, richSpecPath], compilerOptions);
    const diagnostics = ts.getPreEmitDiagnostics(program);
    const formatted = diagnostics.map((d) =>
      ts.flattenDiagnosticMessageText(d.messageText, "\n"),
    );
    assert.deepEqual(formatted, []);
  } finally {
    rmSync(tempDir, { recursive: true, force: true });
  }
});

test("compiler validates stage metadata fail-closed and compiled test body executes stages, GuardianSuite, custom blocks, and teardown in exact order", async () => {
  // Invalid manifests fail closed with UI_STAGES_MANIFEST_INVALID
  assert.throws(
    () => compileUiStagesToPlaywrightSpec({ scenario_id: "bad" } as any),
    /UI_STAGES_MANIFEST_INVALID/,
  );
  assert.throws(
    () =>
      compileUiStagesToPlaywrightSpec({
        ...baseManifest,
        ui_stages: [{ ...baseManifest.ui_stages[0], stage_id: "preamble" }],
      }),
    /UI_STAGES_MANIFEST_INVALID/,
  );
  assert.throws(
    () =>
      compileUiStagesToPlaywrightSpec({
        ...baseManifest,
        ui_stages: [baseManifest.ui_stages[0], baseManifest.ui_stages[0]],
      }),
    /UI_STAGES_MANIFEST_INVALID/,
  );
  assert.throws(
    () =>
      compileUiStagesToPlaywrightSpec({
        ...baseManifest,
        ui_stages: [{ ...baseManifest.ui_stages[0], title: "   " }],
      }),
    /UI_STAGES_MANIFEST_INVALID/,
  );

  // Compile a manifest with preamble, stage custom block, epilogue, and Guardian checkpoints,
  // transpile to JS, and execute the registered test callback against deterministic fakes.
  const initial = compileUiStagesToPlaywrightSpec(baseManifest);
  const withHooks = initial.specSource
    .replace(
      "// @testlab-custom-start:preamble\n  // @testlab-custom-end:preamble",
      "// @testlab-custom-start:preamble\n  (page as any).__events.push('custom:preamble');\n  // @testlab-custom-end:preamble",
    )
    .replace(
      "// @testlab-custom-start:stage_1\n    // @testlab-custom-end:stage_1",
      "// @testlab-custom-start:stage_1\n    (page as any).__events.push('custom:stage_1');\n    // @testlab-custom-end:stage_1",
    )
    .replace(
      "// @testlab-custom-start:stage_2\n    // @testlab-custom-end:stage_2",
      "// @testlab-custom-start:stage_2\n    (page as any).__events.push('custom:stage_2');\n    // @testlab-custom-end:stage_2",
    )
    .replace(
      "// @testlab-custom-start:epilogue\n  // @testlab-custom-end:epilogue",
      "// @testlab-custom-start:epilogue\n  (page as any).__events.push('custom:epilogue');\n  // @testlab-custom-end:epilogue",
    );

  const recompiled = compileUiStagesToPlaywrightSpec(baseManifest, withHooks);
  const transpiled = ts.transpileModule(recompiled.specSource, {
    compilerOptions: {
      target: ts.ScriptTarget.ES2022,
      module: ts.ModuleKind.CommonJS,
    },
  }).outputText;

  const events: string[] = [];
  let registeredTitle = "";
  let registeredFn: ((fixtures: any, testInfo: any) => Promise<void>) | null = null;
  const softAssertions: Array<{ actual: unknown; expected: unknown; message?: string }> = [];

  const fakePlaywrightTest = {
    test: Object.assign(
      (title: string, fn: (fixtures: any, testInfo: any) => Promise<void>) => {
        registeredTitle = title;
        registeredFn = fn;
      },
      {
        step: async (label: string, body: () => Promise<void>) => {
          events.push(`step:start:${label}`);
          await body();
          events.push(`step:end:${label}`);
        },
      },
    ),
    expect: Object.assign(
      (actual: unknown) => ({
        toBe: (expected: unknown) => assert.equal(actual, expected),
      }),
      {
        soft: (actual: unknown, message?: string) => ({
          toBe: (expected: unknown) => {
            softAssertions.push({ actual, expected, message });
          },
        }),
      },
    ),
  };

  const fakeTestlabPlaywright = {
    RuntimeHygieneCollector: {
      attach: (_page: unknown) => {
        events.push("collector:attach");
        return {
          detach: () => {
            events.push("collector:detach");
          },
        };
      },
    },
    executeUiStage: async (_page: unknown, stage: { stage_id: string }, ctx: any) => {
      assert.equal(ctx.packageDir, "/tmp/pkg-dir");
      assert.ok(ctx.runtimeCollector);
      events.push(`executeUiStage:${stage.stage_id}`);
    },
    GuardianSuite: {
      run: async (_page: unknown, opts: { stageId: string; mode: string; artifactDir: string }) => {
        assert.equal(opts.artifactDir, "/tmp/pw-out");
        events.push(`guardian:${opts.stageId}:${opts.mode}`);
        return {
          status: "warning",
          failed_count: 0,
          warning_count: 1,
          findings: [
            {
              code: "CONTRAST_GLASS_MARGINAL",
              severity: "warning",
              message: "marginal contrast",
            },
          ],
          matrix: [],
        };
      },
    },
    commitInspectorStagedEdit: async () => {},
    pickViewport3D: async () => {},
    waitForApiV2Barrier: async () => {},
  };

  const moduleExports: Record<string, unknown> = {};
  const customRequire = (specifier: string) => {
    if (specifier === "@playwright/test") return fakePlaywrightTest;
    if (specifier === "@testlab/playwright") return fakeTestlabPlaywright;
    throw new Error(`Unexpected runtime require('${specifier}')`);
  };

  const evaluator = new Function("exports", "require", transpiled);
  evaluator(moduleExports, customRequire);

  assert.equal(registeredTitle, "cr-inspector: CR Inspector");
  assert.ok(registeredFn, "Expected compiled spec to register a Playwright test()");

  let currentUrl = "about:blank";
  const fakePage = {
    __events: events,
    url: () => currentUrl,
    goto: async (targetUrl: string) => {
      currentUrl = `http://127.0.0.1:3000${targetUrl}`;
      events.push(`page:goto:${targetUrl}`);
    },
    once: (_ev: string, _cb: () => void) => {},
  };
  const fakeTestInfo = {
    outputDir: "/tmp/pw-out",
    project: { testDir: "/tmp/pkg-dir" },
  };

  await registeredFn!({ page: fakePage }, fakeTestInfo);

  assert.deepEqual(events, [
    "collector:attach",
    "custom:preamble",
    "page:goto:/workspace",
    "step:start:stage_1: Select object",
    "executeUiStage:stage_1",
    "guardian:stage_1:quick",
    "custom:stage_1",
    "step:end:stage_1: Select object",
    "step:start:stage_2: Apply Ms",
    "executeUiStage:stage_2",
    "guardian:stage_2:full_matrix",
    "custom:stage_2",
    "step:end:stage_2: Apply Ms",
    "custom:epilogue",
    "collector:detach",
  ]);
  // Warnings without fail_on_warning only assert failed_count === 0
  assert.equal(softAssertions.length, 2);
  assert.ok(softAssertions.every((a) => a.actual === 0 && a.expected === 0));
});

