import type {
  ScenarioManifestV1,
  UiGuardianPolicy,
  UiSeedSpec,
  UiStageSpec,
} from "@testlab/contracts";

export interface CompileUiStagesOptions {
  readonly allowDropCustomBlocks?: boolean;
}

export interface CompileUiStagesResult {
  readonly specSource: string;
  readonly preservedBlockIds: string[];
}

export interface UiStagesCompileManifestInput {
  readonly scenario_id?: string;
  readonly id?: string;
  readonly title?: string;
  readonly name?: string;
  readonly ui_seed?: UiSeedSpec;
  readonly ui_stages?: readonly UiStageSpec[];
  readonly ui_guardian_policy?: UiGuardianPolicy;
}

const CUSTOM_MARKER_LINE_RE =
  /^[ \t]*\/\/[ \t]*@testlab-custom-(start|end):([A-Za-z0-9][A-Za-z0-9_.-]*)[ \t]*$/;
const ANY_CUSTOM_MARKER_TOKEN_RE = /@testlab-custom-(?:start|end)/;
const STAGE_ID_RE = /^[A-Za-z0-9][A-Za-z0-9_-]{0,63}$/;
const RESERVED_CUSTOM_BLOCK_IDS = new Set<string>(["preamble", "epilogue"]);

function hasAuthoredCustomContent(body: string | undefined): body is string {
  return typeof body === "string" && body.trim().length > 0;
}

function canonicalizeJsonValue(value: unknown): unknown {
  if (value === null || typeof value === "boolean" || typeof value === "string") {
    return value;
  }
  if (typeof value === "number") {
    if (!Number.isFinite(value)) {
      throw new Error(
        `UI_STAGES_NON_FINITE_NUMBER: cannot compile non-finite number '${String(value)}' into Playwright spec.`,
      );
    }
    return Object.is(value, -0) ? 0 : value;
  }
  if (Array.isArray(value)) {
    return value.map((entry) => canonicalizeJsonValue(entry === undefined ? null : entry));
  }
  if (typeof value === "object" && value !== null) {
    const record = value as Record<string, unknown>;
    const sortedKeys = Object.keys(record)
      .filter((key) => record[key] !== undefined)
      .sort((a, b) => (a < b ? -1 : a > b ? 1 : 0));
    const out: Record<string, unknown> = {};
    for (const key of sortedKeys) {
      out[key] = canonicalizeJsonValue(record[key]);
    }
    return out;
  }
  return null;
}

function formatCanonicalTsLiteral(value: unknown, baseIndent = ""): string {
  const serialized = JSON.stringify(canonicalizeJsonValue(value), null, 2);
  if (!baseIndent || !serialized.includes("\n")) {
    return serialized;
  }
  return serialized
    .split("\n")
    .map((line, idx) => (idx === 0 ? line : `${baseIndent}${line}`))
    .join("\n");
}

function resolveEffectiveGuardianMode(
  stage: UiStageSpec,
  policy: UiGuardianPolicy | undefined,
  fullMatrixStageIds: ReadonlySet<string>,
): "none" | "quick" | "full_matrix" {
  const stageId = stage.stage_id.trim();
  if (stage.guardian_checkpoint === "full_matrix" || fullMatrixStageIds.has(stageId)) {
    return "full_matrix";
  }
  if (stage.guardian_checkpoint === "quick" || policy?.quick_on_every_stage === true) {
    return "quick";
  }
  return "none";
}

function appendCustomBlockLines(
  lines: string[],
  blockId: string,
  indent: string,
  existingBlocks: ReadonlyMap<string, string>,
  preservedBlockIds: string[],
): void {
  const customBody = existingBlocks.get(blockId);
  lines.push(`${indent}// @testlab-custom-start:${blockId}`);
  if (hasAuthoredCustomContent(customBody)) {
    preservedBlockIds.push(blockId);
    lines.push(customBody);
  }
  lines.push(`${indent}// @testlab-custom-end:${blockId}`);
}

/**
 * Extracts all `// @testlab-custom-start:<id> ... // @testlab-custom-end:<id>` blocks from an
 * existing `scenario.spec.ts` source string, normalizing CRLF line endings to `\n` and failing
 * closed on unclosed, mismatched, nested, duplicate, or syntactically malformed markers.
 */
export function extractCustomSpecBlocks(specSource: string): Map<string, string> {
  const normalized = specSource.replace(/\r\n?/g, "\n");
  const lines = normalized.split("\n");
  const blocks = new Map<string, string>();

  let activeBlock: {
    readonly id: string;
    readonly startLine: number;
    readonly bodyLines: string[];
  } | null = null;

  for (let i = 0; i < lines.length; i += 1) {
    const line = lines[i]!;
    const lineNo = i + 1;
    const match = CUSTOM_MARKER_LINE_RE.exec(line);

    if (!match) {
      if (ANY_CUSTOM_MARKER_TOKEN_RE.test(line)) {
        throw new Error(
          `CUSTOM_BLOCK_MALFORMED: invalid @testlab-custom marker syntax on line ${lineNo}: '${line.trim()}'.`,
        );
      }
      if (activeBlock !== null) {
        activeBlock.bodyLines.push(line);
      }
      continue;
    }

    const markerKind = match[1] as "start" | "end";
    const blockId = match[2]!;

    if (markerKind === "start") {
      if (activeBlock !== null) {
        throw new Error(
          `CUSTOM_BLOCK_MALFORMED: nested or unclosed '// @testlab-custom-start:${activeBlock.id}' (line ${activeBlock.startLine}) before '// @testlab-custom-start:${blockId}' (line ${lineNo}).`,
        );
      }
      if (blocks.has(blockId)) {
        throw new Error(
          `CUSTOM_BLOCK_MALFORMED: duplicate '// @testlab-custom-start:${blockId}' on line ${lineNo}.`,
        );
      }
      activeBlock = {
        id: blockId,
        startLine: lineNo,
        bodyLines: [],
      };
    } else {
      if (activeBlock === null) {
        throw new Error(
          `CUSTOM_BLOCK_MALFORMED: unexpected '// @testlab-custom-end:${blockId}' on line ${lineNo} without a matching start marker.`,
        );
      }
      if (activeBlock.id !== blockId) {
        throw new Error(
          `CUSTOM_BLOCK_MALFORMED: mismatched '// @testlab-custom-end:${blockId}' on line ${lineNo}; expected '// @testlab-custom-end:${activeBlock.id}' (opened on line ${activeBlock.startLine}).`,
        );
      }
      blocks.set(blockId, activeBlock.bodyLines.join("\n"));
      activeBlock = null;
    }
  }

  if (activeBlock !== null) {
    throw new Error(
      `CUSTOM_BLOCK_MALFORMED: unclosed '// @testlab-custom-start:${activeBlock.id}' opened on line ${activeBlock.startLine}.`,
    );
  }

  return blocks;
}

/**
 * Deterministically compiles `manifest.ui_stages[]` into an executable `@playwright/test`
 * `scenario.spec.ts` module without fixed timer sleeps, preserving non-empty
 * `// @testlab-custom-start:<id>` blocks and failing closed with `CUSTOM_BLOCK_ORPHANED:<stage_id>`
 * if a removed stage carries authored custom code unless `options?.allowDropCustomBlocks === true`.
 */
export function compileUiStagesToPlaywrightSpec(
  manifest: ScenarioManifestV1 | UiStagesCompileManifestInput,
  existingSpecSource?: string,
  options?: CompileUiStagesOptions,
): CompileUiStagesResult {
  if (!manifest || typeof manifest !== "object" || !Array.isArray(manifest.ui_stages)) {
    throw new Error(
      "UI_STAGES_MANIFEST_INVALID: compileUiStagesToPlaywrightSpec requires manifest.ui_stages to be an array.",
    );
  }

  const stages = manifest.ui_stages;
  const manifestStageIds = new Set<string>();
  for (let idx = 0; idx < stages.length; idx += 1) {
    const stage = stages[idx];
    const stageId = typeof stage?.stage_id === "string" ? stage.stage_id.trim() : "";
    if (!STAGE_ID_RE.test(stageId)) {
      throw new Error(
        `UI_STAGES_MANIFEST_INVALID: ui_stages[${idx}].stage_id '${String(stage?.stage_id)}' is not a valid stage identifier.`,
      );
    }
    if (RESERVED_CUSTOM_BLOCK_IDS.has(stageId)) {
      throw new Error(
        `UI_STAGES_MANIFEST_INVALID: ui_stages[${idx}].stage_id '${stageId}' conflicts with reserved custom block marker '${stageId}'.`,
      );
    }
    if (manifestStageIds.has(stageId)) {
      throw new Error(
        `UI_STAGES_MANIFEST_INVALID: duplicate stage_id '${stageId}' in manifest.ui_stages.`,
      );
    }
    const stageTitle = typeof stage?.title === "string" ? stage.title.trim() : "";
    if (!stageTitle) {
      throw new Error(
        `UI_STAGES_MANIFEST_INVALID: ui_stages[${idx}].title must be a non-empty string.`,
      );
    }
    manifestStageIds.add(stageId);
  }

  const existingBlocks =
    typeof existingSpecSource === "string" && existingSpecSource.length > 0
      ? extractCustomSpecBlocks(existingSpecSource)
      : new Map<string, string>();

  const orphanedStageIds: string[] = [];
  for (const [blockId, body] of existingBlocks.entries()) {
    if (RESERVED_CUSTOM_BLOCK_IDS.has(blockId)) {
      continue;
    }
    if (!manifestStageIds.has(blockId) && hasAuthoredCustomContent(body)) {
      orphanedStageIds.push(blockId);
    }
  }

  if (orphanedStageIds.length > 0 && options?.allowDropCustomBlocks !== true) {
    throw new Error(
      `CUSTOM_BLOCK_ORPHANED:${orphanedStageIds[0]} — refusing to drop non-empty custom block(s) for removed stage(s) [${orphanedStageIds.join(", ")}] without allowDropCustomBlocks: true.`,
    );
  }

  const rawId =
    typeof manifest.scenario_id === "string" && manifest.scenario_id.trim().length > 0
      ? manifest.scenario_id.trim()
      : typeof (manifest as UiStagesCompileManifestInput).id === "string" &&
          (manifest as UiStagesCompileManifestInput).id!.trim().length > 0
        ? (manifest as UiStagesCompileManifestInput).id!.trim()
        : "ui-scenario";

  const rawTitle =
    typeof manifest.title === "string" && manifest.title.trim().length > 0
      ? manifest.title.trim()
      : typeof (manifest as UiStagesCompileManifestInput).name === "string" &&
          (manifest as UiStagesCompileManifestInput).name!.trim().length > 0
        ? (manifest as UiStagesCompileManifestInput).name!.trim()
        : rawId;

  const hasSeed = manifest.ui_seed !== undefined && manifest.ui_seed !== null;
  const hasPolicy =
    manifest.ui_guardian_policy !== undefined && manifest.ui_guardian_policy !== null;
  const policy = hasPolicy ? manifest.ui_guardian_policy : undefined;
  const fullMatrixStageIds = new Set<string>(
    (policy?.full_matrix_stages ?? []).map((id) => id.trim()).filter(Boolean),
  );

  const stageModes = stages.map((stage) =>
    resolveEffectiveGuardianMode(stage, policy, fullMatrixStageIds),
  );
  const hasAnyGuardianCheckpoint = stageModes.some((mode) => mode !== "none");

  const lines: string[] = [
    "// Generated by @testlab/playwright compileUiStagesToPlaywrightSpec — deterministic output.",
    'import { expect, test } from "@playwright/test";',
    "import {",
    "  commitInspectorStagedEdit,",
    "  executeUiStage,",
    "  GuardianSuite,",
    "  pickViewport3D,",
    "  RuntimeHygieneCollector,",
    "  type StageExecutionContext,",
    "  type UiGuardianPolicy,",
    "  type UiSeedSpec,",
    "  type UiStageSpec,",
    "  waitForApiV2Barrier,",
    '} from "@testlab/playwright";',
    "",
    `const SCENARIO_ID = ${JSON.stringify(rawId)};`,
    `const SCENARIO_TITLE = ${JSON.stringify(rawTitle)};`,
  ];

  if (hasSeed) {
    lines.push(`const UI_SEED: UiSeedSpec = ${formatCanonicalTsLiteral(manifest.ui_seed)};`);
  }
  if (hasPolicy) {
    lines.push(
      `const UI_GUARDIAN_POLICY: UiGuardianPolicy = ${formatCanonicalTsLiteral(manifest.ui_guardian_policy)};`,
    );
  }

  lines.push("");
  if (stages.length === 0) {
    lines.push("const UI_STAGES = {} as const satisfies Record<string, UiStageSpec>;");
  } else {
    lines.push("const UI_STAGES = {");
    for (const stage of stages) {
      const stageId = stage.stage_id.trim();
      const normalizedStage: UiStageSpec = {
        ...stage,
        stage_id: stageId,
        title: stage.title.trim(),
      };
      lines.push(
        `  ${JSON.stringify(stageId)}: ${formatCanonicalTsLiteral(normalizedStage, "  ")},`,
      );
    }
    lines.push("} as const satisfies Record<string, UiStageSpec>;");
  }

  lines.push("");
  lines.push("test(`${SCENARIO_ID}: ${SCENARIO_TITLE}`, async ({ page }, testInfo) => {");
  lines.push(
    "  const env = (globalThis as { process?: { env?: Record<string, string | undefined> } }).process?.env;",
  );
  if (hasAnyGuardianCheckpoint) {
    lines.push(
      "  const guardianArtifactDir =",
      "    env?.TESTLAB_GUARDIAN_ARTIFACT_DIR ??",
      "    env?.TESTLAB_ARTIFACT_DIR ??",
      "    testInfo.outputDir;",
    );
  }

  if (!hasSeed && !hasPolicy) {
    lines.push("  const runtimeCollector = RuntimeHygieneCollector.attach(page);");
  } else {
    lines.push("  const runtimeCollector = RuntimeHygieneCollector.attach(page, {");
    if (hasPolicy) {
      lines.push("    expectedConsoleErrors: UI_GUARDIAN_POLICY.expected_console_errors,");
      lines.push("    expectedHttpErrors: UI_GUARDIAN_POLICY.expected_http_errors,");
    }
    if (hasSeed) {
      lines.push("    seedKind: UI_SEED.kind,");
    }
    lines.push("  });");
  }

  lines.push("  page.once(\"close\", () => {");
  lines.push("    runtimeCollector.detach();");
  lines.push("  });");
  lines.push("  const stageCtx: StageExecutionContext = {");
  lines.push("    apiBaseUrl: env?.CONTROL_ROOM_API_BASE ?? env?.TESTLAB_TARGET_OBSERVER_URL,");
  lines.push("    packageDir: env?.TESTLAB_PACKAGE_DIR ?? testInfo.project.testDir,");
  lines.push("    runtimeCollector,");
  lines.push("  };");
  if (stages.length === 0) {
    lines.push("  void UI_STAGES;");
    lines.push("  void stageCtx;");
  }

  const preservedBlockIds: string[] = [];

  lines.push("");
  appendCustomBlockLines(lines, "preamble", "  ", existingBlocks, preservedBlockIds);

  lines.push("");
  lines.push("  if (page.url() === \"about:blank\") {");
  lines.push("    await page.goto(\"/workspace\", { waitUntil: \"domcontentloaded\" });");
  lines.push("  }");

  for (let idx = 0; idx < stages.length; idx += 1) {
    const stage = stages[idx]!;
    const stageId = stage.stage_id.trim();
    const stageTitle = stage.title.trim();
    const stepLabel = `${stageId}: ${stageTitle}`;
    const guardianMode = stageModes[idx]!;

    lines.push("");
    lines.push(`  await test.step(${JSON.stringify(stepLabel)}, async () => {`);
    lines.push(`    await executeUiStage(page, UI_STAGES[${JSON.stringify(stageId)}], stageCtx);`);

    if (guardianMode !== "none") {
      lines.push("    const guardianReport = await GuardianSuite.run(page, {");
      lines.push("      artifactDir: guardianArtifactDir,");
      lines.push(`      mode: ${JSON.stringify(guardianMode)},`);
      if (hasPolicy) {
        lines.push("      policy: UI_GUARDIAN_POLICY,");
      }
      lines.push("      runtimeCollector,");
      if (hasSeed) {
        lines.push("      seedKind: UI_SEED.kind,");
      }
      lines.push(`      stageId: ${JSON.stringify(stageId)},`);
      lines.push("    });");
      lines.push("    expect");
      lines.push("      .soft(");
      lines.push("        guardianReport.failed_count,");
      lines.push(
        `        \`GuardianSuite failed findings on ${stageId}: \${guardianReport.findings.filter((f) => f.severity === "failed").map((f) => \`\${f.code} (\${f.message})\`).join("; ")}\`,`,
      );
      lines.push("      )");
      lines.push("      .toBe(0);");
      if (hasPolicy) {
        lines.push("    if (UI_GUARDIAN_POLICY.fail_on_warning) {");
        lines.push("      expect");
        lines.push("        .soft(");
        lines.push("          guardianReport.warning_count,");
        lines.push(
          `          \`GuardianSuite escalated warnings on ${stageId}: \${guardianReport.findings.filter((f) => f.severity === "warning").map((f) => \`\${f.code} (\${f.message})\`).join("; ")}\`,`,
        );
        lines.push("        )");
        lines.push("        .toBe(0);");
        lines.push("    }");
      }
    }

    appendCustomBlockLines(lines, stageId, "    ", existingBlocks, preservedBlockIds);
    lines.push("  });");
  }

  lines.push("");
  appendCustomBlockLines(lines, "epilogue", "  ", existingBlocks, preservedBlockIds);

  lines.push("");
  lines.push("  runtimeCollector.detach();");
  lines.push("});");

  return {
    specSource: `${lines.join("\n")}\n`,
    preservedBlockIds,
  };
}
