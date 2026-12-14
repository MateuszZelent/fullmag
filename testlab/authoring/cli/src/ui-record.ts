import { createHash } from "node:crypto";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import type http from "node:http";
import path from "node:path";

import YAML from "yaml";

import {
  validateScenarioManifest,
  validateUiStagesManifest,
  type ScenarioManifestV1,
  type UiGuardianPolicy,
  type UiSeedSpec,
  type UiStageSpec,
  type WebGlProfile,
} from "@testlab/contracts";
import type {
  FullmagRecorderSessionHost as FullmagRecorderSessionHostType,
  RecorderSessionSnapshot,
  RecorderWireCommand,
} from "@testlab/playwright";
import { compileUiStagesToPlaywrightSpec } from "@testlab/playwright/compiler";

import {
  createAuthenticatedHubClient,
  decodePulledFmsArchiveBytes,
  resolveSafePulledFilePath,
  type HubApiClient,
} from "./auth-client.js";
import {
  startModeALoopbackMultiplexer,
  type ModeARecorderRouteContext,
} from "./mode-a-multiplexer.js";

export interface CompileUiScenarioDirectoryOptions {
  readonly allowDropCustomBlocks?: boolean;
  readonly write?: boolean;
}

export interface CompileUiScenarioDirectoryResult {
  readonly ok: true;
  readonly scenario_id: string;
  readonly directory: string;
  readonly spec_path: string;
  readonly spec_source: string;
  readonly preserved_block_ids: readonly string[];
}

export interface ModeARecorderShellHtmlOptions {
  readonly scenarioId?: string;
  readonly iframePath?: string;
}

export interface ModeABrowserDriverContext {
  readonly muxOrigin: string;
  readonly targetOrigin: string;
  readonly host: FullmagRecorderSessionHostType;
  readonly saveNow: () => Promise<void>;
  readonly finishSession: () => Promise<void>;
}

export interface RunModeAUiRecorderOptions {
  readonly scenarioId: string;
  readonly targetUrl?: string;
  readonly apiTargetUrl?: string;
  readonly offlineDir?: string | null;
  readonly hubUrl?: string | null;
  readonly token?: string | null;
  readonly fetchImpl?: typeof fetch;
  readonly webglProfile?: WebGlProfile;
  readonly headless?: boolean;
  readonly allowDropCustomBlocks?: boolean;
  readonly browserDriver?: (ctx: ModeABrowserDriverContext) => Promise<void>;
}

export interface RunModeAUiRecorderResult {
  readonly ok: true;
  readonly scenario_id: string;
  readonly mux_origin: string;
  readonly stages_count: number;
  readonly ui_seed: UiSeedSpec | null;
  readonly offline_dir: string | null;
  readonly recorder_session_id: string | null;
  readonly saved_version_id: string | null;
}

function escapeHtml(raw: string): string {
  return raw
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;")
    .replace(/'/g, "&#39;");
}

function buildWebGlLaunchArgs(profile: WebGlProfile): string[] {
  if (profile === "nvidia_egl") {
    return [
      "--use-gl=angle",
      "--use-angle=gl-egl",
      "--ignore-gpu-blocklist",
      "--enable-gpu-rasterization",
      "--enable-zero-copy",
      "--window-size=1760,940",
    ];
  }
  return [
    "--use-gl=angle",
    "--use-angle=swiftshader-webgl",
    "--enable-unsafe-swiftshader",
    "--ignore-gpu-blocklist",
    "--enable-webgl2-compute-context",
    "--window-size=1760,940",
  ];
}

/**
 * Deterministically compiles `scenario.yaml` (`ui_stages[]`) in `<dir>` into `scenario.spec.ts`
 * via `@testlab/playwright/compiler` without loading `@playwright/test`.
 */
export function compileUiScenarioDirectory(
  rawDirPath: string,
  options?: CompileUiScenarioDirectoryOptions,
): CompileUiScenarioDirectoryResult {
  const directory = path.resolve(rawDirPath);
  const manifestPath = path.join(directory, "scenario.yaml");
  if (!existsSync(manifestPath)) {
    throw new Error(`MANIFEST_NOT_FOUND: Brak pliku scenario.yaml w '${directory}'.`);
  }

  const rawManifestText = readFileSync(manifestPath, "utf8");
  let parsedManifestObj: unknown;
  try {
    parsedManifestObj = YAML.parse(rawManifestText);
  } catch (err) {
    throw new Error(
      `INVALID_YAML: Błąd parsowania scenario.yaml: ${err instanceof Error ? err.message : String(err)}`,
    );
  }
  if (!parsedManifestObj || typeof parsedManifestObj !== "object" || Array.isArray(parsedManifestObj)) {
    throw new Error("INVALID_MANIFEST_ROOT: Plik scenario.yaml musi zawierać obiekt mapujący pola.");
  }

  const uiValidation = validateUiStagesManifest(parsedManifestObj as Record<string, unknown>);
  if (!uiValidation.ok) {
    const details = uiValidation.errors
      .map((e) => `${e.field} [${e.code}]: ${e.message}`)
      .join("; ");
    throw new Error(`UI_STAGES_MANIFEST_INVALID: ${details}`);
  }

  const manifestValidation = validateScenarioManifest(parsedManifestObj as Record<string, unknown>);
  if (!manifestValidation.ok || !manifestValidation.manifest) {
    const details = manifestValidation.errors
      .map((e) => `${e.field} [${e.code}]: ${e.message}`)
      .join("; ");
    throw new Error(`SCENARIO_MANIFEST_INVALID: ${details}`);
  }

  const manifest = manifestValidation.manifest;
  if (manifest.mode !== "ui" || !Array.isArray(manifest.ui_stages)) {
    throw new Error(
      `UI_STAGES_REQUIRED: Scenariusz '${manifest.scenario_id}' musi mieć mode: ui oraz tablicę ui_stages[].`,
    );
  }

  const specPath = path.join(directory, "scenario.spec.ts");
  const existingSpecSource = existsSync(specPath) ? readFileSync(specPath, "utf8") : undefined;

  const compiled = compileUiStagesToPlaywrightSpec(manifest, existingSpecSource, {
    allowDropCustomBlocks: options?.allowDropCustomBlocks === true,
  });

  if (options?.write !== false) {
    writeFileSync(specPath, compiled.specSource, "utf8");
  }

  return {
    ok: true,
    scenario_id: manifest.scenario_id,
    directory,
    spec_path: specPath,
    spec_source: compiled.specSource,
    preserved_block_ids: compiled.preservedBlockIds,
  };
}

/**
 * Builds the `1760×900` Mode A recorder shell HTML (`1440×900` `<iframe id="fmv-target-frame" src="/workspace">`
 * + `320 px` `<StageRecorderRail>` side-by-side so the rail never occludes the Control Room Inspector).
 */
export function buildModeARecorderShellHtml(options?: ModeARecorderShellHtmlOptions): string {
  const scenarioLabel = escapeHtml(options?.scenarioId?.trim() || "ui-scenario");
  const iframeSrc = escapeHtml(options?.iframePath?.trim() || "/workspace");

  return `<!doctype html>
<html lang="pl">
<head>
  <meta charset="utf-8" />
  <title>FullMagValid Mode A Recorder — ${scenarioLabel}</title>
  <style>
    :root {
      --fm-bg: #181825;
      --fm-surface: #1e1e2e;
      --fm-raised: #24273a;
      --fm-border: #313244;
      --fm-text: #cdd6f4;
      --fm-muted: #a6adc8;
      --fm-accent: #89b4fa;
      --fm-accent-ink: #11111b;
      --fm-ok: #a6e3a1;
      --fm-warn: #f9e2af;
      --fm-danger: #f38ba8;
    }
    * { box-sizing: border-box; }
    html, body {
      margin: 0;
      padding: 0;
      width: 1760px;
      height: 900px;
      overflow: hidden;
      background: var(--fm-bg);
      color: var(--fm-text);
      font: 12px/1.45 system-ui, -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif;
    }
    .fmv-shell {
      display: flex;
      width: 1760px;
      height: 900px;
    }
    #fmv-target-frame {
      width: 1440px;
      height: 900px;
      flex: 0 0 1440px;
      border: 0;
      background: #11111b;
    }
    .fmv-rail {
      width: 320px;
      height: 900px;
      flex: 0 0 320px;
      border-left: 1px solid var(--fm-border);
      background: var(--fm-surface);
      padding: 12px;
      display: flex;
      flex-direction: column;
      gap: 10px;
      overflow-y: auto;
    }
    .fmv-card {
      padding: 8px 10px;
      border-radius: 8px;
      border: 1px solid var(--fm-border);
      background: var(--fm-raised);
    }
    .fmv-row {
      display: flex;
      align-items: center;
      justify-content: space-between;
      gap: 6px;
    }
    .fmv-btn-group {
      display: flex;
      gap: 6px;
      flex-wrap: wrap;
      margin-top: 6px;
    }
    button.fmv-btn {
      cursor: pointer;
      border-radius: 6px;
      border: 1px solid var(--fm-border);
      background: var(--fm-surface);
      color: var(--fm-text);
      padding: 5px 9px;
      font-size: 11px;
      font-weight: 600;
    }
    button.fmv-btn[data-active="true"] {
      background: var(--fm-accent);
      color: var(--fm-accent-ink);
      border-color: var(--fm-accent);
    }
    button.fmv-btn--ok {
      background: var(--fm-ok);
      color: var(--fm-accent-ink);
      border-color: var(--fm-ok);
    }
    .fmv-pill {
      display: inline-block;
      padding: 2px 6px;
      border-radius: 999px;
      font-family: ui-monospace, SFMono-Regular, monospace;
      font-size: 11px;
      background: var(--fm-raised);
      border: 1px solid var(--fm-border);
    }
    .fmv-stages {
      display: flex;
      flex-direction: column;
      gap: 8px;
      flex: 1 1 auto;
      overflow-y: auto;
    }
    .fmv-alert-warn {
      border-color: var(--fm-warn);
      color: var(--fm-warn);
    }
  </style>
</head>
<body>
  <div class="fmv-shell">
    <iframe
      id="fmv-target-frame"
      src="${iframeSrc}"
      width="1440"
      height="900"
      title="Fullmag Control Room (1440x900)"
    ></iframe>
    <aside
      id="fmv-stage-recorder-rail"
      class="fmv-rail"
      data-testid="stage-recorder-rail"
      aria-label="Szyna rejestratora etapów UI"
    >
      <div class="fmv-row">
        <strong>Rejestrator Etapów UI (${scenarioLabel})</strong>
        <span id="fmv-stage-count" class="fmv-pill">0 etap.</span>
      </div>
      <div id="fmv-seed-banner" class="fmv-card" role="status" data-testid="stage0-dirty-prep-banner">
        <strong>Stage 0 (Auto-Seed) · Przygotowanie sceny</strong>
        <div id="fmv-seed-desc" style="margin-top:4px;color:var(--fm-muted);">
          Skonfiguruj Control Room, a następnie użyj Ctrl + Klik na pierwszej akcji testowej.
        </div>
      </div>
      <div class="fmv-card">
        <div style="color:var(--fm-muted);font-weight:600;">Pieczęć etapu:</div>
        <div class="fmv-btn-group" role="group" aria-label="Wybór klawisza pieczętowania etapu">
          <button type="button" class="fmv-btn" id="btn-seal-ctrl" data-testid="rail-seal-ctrl-btn" data-active="true">Ctrl+Klik</button>
          <button type="button" class="fmv-btn" id="btn-seal-alt" data-testid="rail-seal-alt-btn">Alt+Klik</button>
        </div>
      </div>
      <div class="fmv-card">
        <div style="color:var(--fm-muted);font-weight:600;">Akcje przygotowawcze w tle:</div>
        <div class="fmv-btn-group" role="group" aria-label="Tryb śledzenia akcji w tle">
          <button type="button" class="fmv-btn" id="btn-bg-track" data-testid="rail-bg-track-btn" data-active="true">Tło: Śledź</button>
          <button type="button" class="fmv-btn" id="btn-bg-explore" data-testid="rail-bg-explore-btn">Eksploracja (ignoruj)</button>
        </div>
      </div>
      <div id="fmv-drift-box" class="fmv-card fmv-alert-warn" role="alert" data-testid="rail-model-drift-alert" style="display:none;">
        <strong>ModelDriftGuard: wykryto zmianę modelu</strong>
        <div class="fmv-btn-group">
          <button type="button" class="fmv-btn" id="btn-adopt-drift" data-testid="rail-adopt-drift-btn">Dołącz do akcji tła</button>
          <button type="button" class="fmv-btn" id="btn-revert-drift" data-testid="rail-revert-drift-btn">Cofnij zmianę</button>
        </div>
      </div>
      <div class="fmv-card">
        <div class="fmv-row">
          <strong id="fmv-pending-count">Akcje przygotowawcze (0)</strong>
          <button type="button" class="fmv-btn" id="btn-clear-pending">Wyczyść</button>
        </div>
        <div class="fmv-btn-group">
          <button type="button" class="fmv-btn" id="btn-seal-now" data-testid="rail-seal-stage-now-btn">+ Zamknij etap teraz</button>
        </div>
      </div>
      <div id="fmv-stage-list" class="fmv-stages" role="list" aria-label="Nagrane etapy testu UI"></div>
      <div class="fmv-btn-group" style="margin-top:auto;">
        <button type="button" class="fmv-btn fmv-btn--ok" id="btn-save" data-testid="rail-save-session-btn">Zapisz pakiet</button>
        <button type="button" class="fmv-btn" id="btn-finish" data-testid="rail-finish-session-btn">Zakończ sesję</button>
      </div>
    </aside>
  </div>
  <script>
    (() => {
      async function sendCmd(command) {
        const res = await fetch("/__fmv_recorder__/api/command", {
          method: "POST",
          headers: { "content-type": "application/json" },
          body: JSON.stringify({ command }),
        });
        if (res.ok) {
          const data = await res.json();
          if (data && data.snapshot) renderSnapshot(data.snapshot);
        }
      }
      function renderSnapshot(snap) {
        if (!snap) return;
        document.getElementById("fmv-stage-count").textContent = snap.stages.length + " etap.";
        document.getElementById("btn-seal-ctrl").setAttribute("data-active", String(snap.sealModifier === "ctrl"));
        document.getElementById("btn-seal-alt").setAttribute("data-active", String(snap.sealModifier === "alt"));
        document.getElementById("btn-bg-track").setAttribute("data-active", String(snap.backgroundTracking === "track"));
        document.getElementById("btn-bg-explore").setAttribute("data-active", String(snap.backgroundTracking === "ignore_explore"));
        document.getElementById("fmv-pending-count").textContent =
          "Akcje przygotowawcze (" + (snap.pendingSetupActions ? snap.pendingSetupActions.length : 0) + ")";
        const seedDesc = document.getElementById("fmv-seed-desc");
        if (snap.autoSeedCaptured && snap.uiSeed) {
          seedDesc.textContent = "Zapisano Stage 0 (" + snap.uiSeed.kind + ")";
        }
        const driftBox = document.getElementById("fmv-drift-box");
        driftBox.style.display = snap.unresolvedExplorationDrift ? "block" : "none";
        const list = document.getElementById("fmv-stage-list");
        list.replaceChildren();
        snap.stages.forEach((st, idx) => {
          const card = document.createElement("div");
          card.className = "fmv-card";
          card.setAttribute("role", "listitem");
          const top = document.createElement("div");
          top.className = "fmv-row";
          const titleEl = document.createElement("strong");
          titleEl.textContent = "#" + (idx + 1) + " " + st.title;
          const delBtn = document.createElement("button");
          delBtn.className = "fmv-btn";
          delBtn.textContent = "Usuń";
          delBtn.onclick = () => sendCmd({ type: "delete_stage", stageId: st.stage_id });
          top.appendChild(titleEl);
          top.appendChild(delBtn);
          card.appendChild(top);
          list.appendChild(card);
        });
      }
      document.getElementById("btn-seal-ctrl").onclick = () => sendCmd({ type: "set_seal_modifier", sealModifier: "ctrl" });
      document.getElementById("btn-seal-alt").onclick = () => sendCmd({ type: "set_seal_modifier", sealModifier: "alt" });
      document.getElementById("btn-bg-track").onclick = () => sendCmd({ type: "set_background_tracking", mode: "track" });
      document.getElementById("btn-bg-explore").onclick = () => sendCmd({ type: "set_background_tracking", mode: "ignore_explore" });
      document.getElementById("btn-adopt-drift").onclick = () => sendCmd({ type: "adopt_exploration_drift" });
      document.getElementById("btn-revert-drift").onclick = () => sendCmd({ type: "revert_exploration_drift" });
      document.getElementById("btn-clear-pending").onclick = () => sendCmd({ type: "clear_pending_setup_actions" });
      document.getElementById("btn-seal-now").onclick = () => sendCmd({ type: "seal_pending_stage_now" });
      document.getElementById("btn-save").onclick = () => fetch("/__fmv_recorder__/api/save", { method: "POST" });
      document.getElementById("btn-finish").onclick = () => fetch("/__fmv_recorder__/api/finish", { method: "POST" });
      async function poll() {
        try {
          const res = await fetch("/__fmv_recorder__/api/state");
          if (res.ok) {
            const data = await res.json();
            if (data && data.snapshot) renderSnapshot(data.snapshot);
          }
        } catch {}
      }
      void poll();
      setInterval(poll, 600);
    })();
  </script>
</body>
</html>
`;
}

async function readRequestJson<T>(req: http.IncomingMessage): Promise<T> {
  const chunks: Buffer[] = [];
  for await (const chunk of req) {
    chunks.push(Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk));
  }
  const raw = Buffer.concat(chunks).toString("utf8").trim();
  return (raw ? JSON.parse(raw) : {}) as T;
}

function sendJsonResponse(res: http.ServerResponse, status: number, payload: unknown): true {
  res.writeHead(status, {
    "content-type": "application/json; charset=utf-8",
    "cache-control": "no-store",
  });
  res.end(JSON.stringify(payload));
  return true;
}

/**
 * Persists a Mode A recorded session (`ui_seed`, `ui_stages[]`, generated `fixtures/*`,
 * and compiled `scenario.spec.ts`) into a local scenario package directory (`--offline-dir`).
 */
export function persistRecordedScenarioToDirectory(params: {
  readonly scenarioId: string;
  readonly directory: string;
  readonly uiSeed: UiSeedSpec | null;
  readonly stages: readonly UiStageSpec[];
  readonly generatedFixtures: Readonly<Record<string, string>>;
  readonly webglProfile: WebGlProfile;
  readonly allowDropCustomBlocks?: boolean;
}): void {
  const resolvedDir = path.resolve(params.directory);
  mkdirSync(resolvedDir, { recursive: true });

  const manifestPath = path.join(resolvedDir, "scenario.yaml");
  let existingRaw: Record<string, unknown> = {};
  if (existsSync(manifestPath)) {
    try {
      const parsed = YAML.parse(readFileSync(manifestPath, "utf8"));
      if (parsed && typeof parsed === "object" && !Array.isArray(parsed)) {
        existingRaw = parsed as Record<string, unknown>;
      }
    } catch {
      existingRaw = {};
    }
  }

  const hasSolverBarrier = params.stages.some((st) =>
    st.barriers.some((b) => b.kind === "simulation_run_completed"),
  );
  const existingScope =
    existingRaw.ui_scope === "interface_and_solver" ? "interface_and_solver" : "interface_only";
  const uiScope = hasSolverBarrier ? "interface_and_solver" : existingScope;

  const title =
    typeof existingRaw.title === "string" && existingRaw.title.trim().length >= 2
      ? existingRaw.title.trim()
      : typeof existingRaw.name === "string" && existingRaw.name.trim().length >= 2
        ? existingRaw.name.trim()
        : `UI Stage Scenario ${params.scenarioId}`;
  const goal =
    typeof existingRaw.goal === "string" && existingRaw.goal.trim().length >= 3
      ? existingRaw.goal.trim()
      : `Recorded Mode A UI Stage scenario for ${params.scenarioId}.`;

  const defaultPolicy: UiGuardianPolicy = {
    quick_on_every_stage: true,
    check_reduced_transparency: true,
    fail_on_warning: false,
  };
  const guardianPolicy =
    (existingRaw.ui_guardian_policy as UiGuardianPolicy | undefined) ?? defaultPolicy;

  const candidateManifestInput: Record<string, unknown> = {
    schema_version: "testlab/v1",
    scenario_id: params.scenarioId,
    title,
    goal,
    mode: "ui",
    ui_scope: uiScope,
    entrypoint: "scenario.spec.ts",
    target:
      typeof existingRaw.target === "string" && existingRaw.target.trim()
        ? existingRaw.target.trim()
        : "fullmag-control-room",
    profile:
      typeof existingRaw.profile === "string" && existingRaw.profile.trim()
        ? existingRaw.profile.trim()
        : "fullmag-chromium",
    timeout_s:
      typeof existingRaw.timeout_s === "number" && existingRaw.timeout_s >= 1
        ? existingRaw.timeout_s
        : 180,
    webgl_profile: params.webglProfile,
    ...(params.uiSeed ? { ui_seed: params.uiSeed } : {}),
    ui_guardian_policy: guardianPolicy,
    inputs: Array.isArray(existingRaw.inputs) ? existingRaw.inputs : [],
    steps:
      params.stages.length > 0
        ? params.stages.map((st) => ({ step_id: st.stage_id, action: st.title }))
        : [{ step_id: "stage_1", action: "Open Control Room workspace" }],
    assertions:
      params.stages.length > 0
        ? Array.isArray(existingRaw.assertions)
          ? existingRaw.assertions
          : []
        : [
            {
              assertion_id: "a_shell",
              step_id: "stage_1",
              kind: "ui.visible",
              locator: { role: "main" },
              expected: true,
            },
          ],
    ui_stages: params.stages,
  };

  const validated = validateScenarioManifest(candidateManifestInput);
  if (!validated.ok || !validated.manifest || !validated.manifest_yaml) {
    const details = validated.errors
      .map((e) => `${e.field} [${e.code}]: ${e.message}`)
      .join("; ");
    throw new Error(`MODE_A_MANIFEST_SAVE_FAILED: ${details}`);
  }

  for (const [relPath, rawContent] of Object.entries(params.generatedFixtures)) {
    const { normalizedRelPath, targetPath } = resolveSafePulledFilePath(resolvedDir, relPath);
    mkdirSync(path.dirname(targetPath), { recursive: true });
    if (normalizedRelPath.toLowerCase().endsWith(".fms")) {
      writeFileSync(targetPath, decodePulledFmsArchiveBytes(rawContent));
    } else {
      writeFileSync(targetPath, rawContent, "utf8");
    }
  }

  writeFileSync(manifestPath, validated.manifest_yaml, "utf8");

  const specPath = path.join(resolvedDir, "scenario.spec.ts");
  const existingSpec = existsSync(specPath) ? readFileSync(specPath, "utf8") : undefined;
  const compiled = compileUiStagesToPlaywrightSpec(validated.manifest, existingSpec, {
    allowDropCustomBlocks: params.allowDropCustomBlocks === true,
  });
  writeFileSync(specPath, compiled.specSource, "utf8");
}

/**
 * Launches Mode A (`testlab ui record <id>`):
 * 1) Starts the Same-Origin Loopback Multiplexer (`127.0.0.1:0`) serving `/__fmv_recorder__`
 *    and reverse-proxying Control Room HTTP + WebSocket upgrades under `CSP: frame-ancestors 'self'`.
 * 2) Dynamically loads `@testlab/playwright` (`FullmagRecorderSessionHost`) and headed Chromium (`1760×900`)
 *    only at runtime so `@testlab/cli` never triggers top-level `@playwright/test` loading in `Dockerfile.portal`.
 * 3) Synchronizes `ui_seed` + `ui_stages[]` + fixtures to `--offline-dir` and/or Hub (`Bearer fmv_...`).
 */
export function parseWebGlProfileFlag(rawProfile: string | undefined): WebGlProfile {
  if (rawProfile === undefined) {
    return "swiftshader";
  }
  const trimmed = String(rawProfile).trim();
  if (trimmed === "swiftshader" || trimmed === "nvidia_egl") {
    return trimmed;
  }
  throw new Error(
    `Nieprawidłowa wartość flagi --webgl-profile '${String(rawProfile)}'. Dozwolone wartości to wyłącznie 'swiftshader' lub 'nvidia_egl' (brak cichego fallbacku GPU → CPU).`,
  );
}

function computeRecordingStateDigest(
  uiSeed: UiSeedSpec | null,
  stages: readonly UiStageSpec[],
  generatedFixtures: Readonly<Record<string, string>>,
): string {
  const sortedFixtureKeys = Object.keys(generatedFixtures).sort((a, b) => a.localeCompare(b));
  const canonicalFixtures: Record<string, string> = {};
  for (const key of sortedFixtureKeys) {
    canonicalFixtures[key] = generatedFixtures[key]!;
  }
  return createHash("sha256")
    .update(
      JSON.stringify({
        uiSeed: uiSeed ?? null,
        stages,
        generatedFixtures: canonicalFixtures,
      }),
      "utf8",
    )
    .digest("hex");
}

export async function runModeAUiRecorder(
  options: RunModeAUiRecorderOptions,
): Promise<RunModeAUiRecorderResult> {
  const scenarioId = options.scenarioId.trim();
  if (!scenarioId) {
    throw new Error("SCENARIO_ID_REQUIRED: testlab ui record requires a non-empty <scenario_id>.");
  }

  const targetUrl = (
    options.targetUrl ??
    process.env.TESTLAB_UI_TARGET_URL ??
    "http://127.0.0.1:8080"
  ).trim();
  const webglProfile: WebGlProfile = parseWebGlProfileFlag(options.webglProfile);
  const offlineDir = options.offlineDir ? path.resolve(options.offlineDir) : null;

  const hubClient: HubApiClient | null =
    options.hubUrl && options.hubUrl.trim().length > 0
      ? createAuthenticatedHubClient({
          hubUrl: options.hubUrl,
          token: options.token,
          fetchImpl: options.fetchImpl,
        })
      : null;

  let recorderSessionId: string | null = null;
  let savedVersionId: string | null = null;

  if (hubClient) {
    const startRes = await hubClient.requestJson<{
      readonly session?: { readonly recorder_session_id?: string };
    }>("POST", "/api/ui-recorder/sessions", {
      scenario_id: scenarioId,
      mode: "local_headed",
      node_id: "local_workstation",
      webgl_profile: webglProfile,
      viewport_spec: "1440x900",
    });
    if (!startRes.ok) {
      throw new Error(
        `MODE_A_HUB_SESSION_CREATE_FAILED (HTTP ${startRes.status}): ${JSON.stringify(startRes.data)}`,
      );
    }
    recorderSessionId = startRes.data.session?.recorder_session_id ?? null;
  }

  // Dynamic import keeps @playwright/test completely out of static CLI module graph!
  const {
    FullmagRecorderSessionHost,
    buildInjectedRecorderAgentScript,
    createPlaywrightTrustedClickBridge,
  } = await import("@testlab/playwright");

  let hostRef: FullmagRecorderSessionHostType | null = null;
  let finishResolver: (() => void) | null = null;
  const finishedPromise = new Promise<void>((resolve) => {
    finishResolver = resolve;
  });

  let pendingSyncChain: Promise<void> = Promise.resolve();
  function enqueueHubDraftPatch(snapshot: RecorderSessionSnapshot): void {
    if (!hubClient || !recorderSessionId || !hostRef) return;
    const recId = recorderSessionId;
    const fixturesSnapshot = hostRef.getGeneratedFixtures();
    pendingSyncChain = pendingSyncChain
      .then(async () => {
        await hubClient.requestJson(
          "PATCH",
          `/api/ui-recorder/sessions/${encodeURIComponent(recId)}`,
          {
            status: snapshot.status,
            seal_modifier: snapshot.sealModifier,
            background_tracking: snapshot.backgroundTracking,
            auto_seed_captured: snapshot.autoSeedCaptured,
            draft_ui_seed: snapshot.uiSeed,
            draft_ui_stages: snapshot.stages,
            draft_fixtures: fixturesSnapshot,
          },
        );
      })
      .catch(() => {
        // Non-fatal background draft sync; final save-version performs authoritative commit.
      });
  }

  let lastSavedDigest: string | null = null;
  let hubSessionClosed = false;

  async function closeHubSessionIfOpen(): Promise<void> {
    if (!hubClient || !recorderSessionId || hubSessionClosed) return;
    await pendingSyncChain.catch(() => {});
    if (hubSessionClosed) return;
    hubSessionClosed = true;
    await hubClient
      .requestJson("DELETE", `/api/ui-recorder/sessions/${encodeURIComponent(recorderSessionId)}`)
      .catch(() => {});
  }

  async function saveCurrentRecording(closeSessionOnHub: boolean): Promise<void> {
    if (!hostRef) {
      if (closeSessionOnHub) {
        await closeHubSessionIfOpen();
      }
      return;
    }
    await pendingSyncChain;

    const stages = hostRef.getStages();
    const uiSeed = hostRef.getAutoSeed();
    const generatedFixtures = hostRef.getGeneratedFixtures();
    const currentDigest = computeRecordingStateDigest(uiSeed, stages, generatedFixtures);
    const stateChanged = lastSavedDigest !== currentDigest;

    if (stateChanged) {
      if (offlineDir) {
        persistRecordedScenarioToDirectory({
          scenarioId,
          directory: offlineDir,
          uiSeed,
          stages,
          generatedFixtures,
          webglProfile,
          allowDropCustomBlocks: options.allowDropCustomBlocks,
        });
      }

      if (hubClient && recorderSessionId && stages.length > 0 && !hubSessionClosed) {
        const saveRes = await hubClient.requestJson<{
          readonly version?: { readonly version_id?: string };
        }>(
          "POST",
          `/api/ui-recorder/sessions/${encodeURIComponent(recorderSessionId)}/save-version`,
          {
            ui_seed: uiSeed,
            ui_stages: stages,
            webgl_profile: webglProfile,
            package_files: generatedFixtures,
            allow_drop_custom_blocks: options.allowDropCustomBlocks === true,
            close_session: closeSessionOnHub,
          },
        );
        if (!saveRes.ok) {
          throw new Error(
            `MODE_A_HUB_SAVE_VERSION_FAILED (HTTP ${saveRes.status}): ${JSON.stringify(saveRes.data)}`,
          );
        }
        savedVersionId = saveRes.data.version?.version_id ?? savedVersionId;
        if (closeSessionOnHub) {
          hubSessionClosed = true;
        }
      }

      lastSavedDigest = currentDigest;
    }

    if (closeSessionOnHub && !hubSessionClosed) {
      await closeHubSessionIfOpen();
    }
  }

  const mux = await startModeALoopbackMultiplexer({
    targetOrigin: targetUrl,
    apiTargetOrigin: options.apiTargetUrl,
    recorderHtml: () => buildModeARecorderShellHtml({ scenarioId }),
    onRecorderApiRequest: async ({ req, res, pathname }: ModeARecorderRouteContext) => {
      if (!hostRef) {
        return sendJsonResponse(res, 503, { error: "RECORDER_HOST_INITIALIZING" });
      }
      if (req.method === "GET" && pathname === "/__fmv_recorder__/api/state") {
        return sendJsonResponse(res, 200, { snapshot: hostRef.getSnapshot() });
      }
      if (req.method === "POST" && pathname === "/__fmv_recorder__/api/command") {
        const body = await readRequestJson<{ readonly command?: RecorderWireCommand }>(req);
        if (!body.command || typeof body.command.type !== "string") {
          return sendJsonResponse(res, 400, { error: "INVALID_RECORDER_COMMAND" });
        }
        const snapshot = await hostRef.handleWireCommand(body.command);
        return sendJsonResponse(res, 200, { ok: true, snapshot });
      }
      if (req.method === "POST" && pathname === "/__fmv_recorder__/api/save") {
        await saveCurrentRecording(false);
        return sendJsonResponse(res, 200, {
          ok: true,
          saved_version_id: savedVersionId,
          offline_dir: offlineDir,
        });
      }
      if (req.method === "POST" && pathname === "/__fmv_recorder__/api/finish") {
        await saveCurrentRecording(true);
        sendJsonResponse(res, 200, {
          ok: true,
          saved_version_id: savedVersionId,
          offline_dir: offlineDir,
        });
        finishResolver?.();
        return true;
      }
      return false;
    },
  });

  try {
    if (options.browserDriver) {
      const host = new FullmagRecorderSessionHost({
        apiBaseUrl: mux.origin,
        fetchImpl: options.fetchImpl,
        armOneShotTrustedPointerPassthrough: async () => {},
        dispatchTrustedClick: async () => {},
        onSnapshotChange: (snap) => enqueueHubDraftPatch(snap),
      });
      hostRef = host;

      await options.browserDriver({
        muxOrigin: mux.origin,
        targetOrigin: mux.targetOrigin,
        host,
        saveNow: () => saveCurrentRecording(false),
        finishSession: async () => {
          await saveCurrentRecording(true);
          finishResolver?.();
        },
      });

      await saveCurrentRecording(true);
    } else {
      const { chromium } = await import("@playwright/test");
      const browser = await chromium.launch({
        headless: options.headless === true,
        args: buildWebGlLaunchArgs(webglProfile),
      });
      try {
        const context = await browser.newContext({
          viewport: { width: 1760, height: 900 },
        });
        const page = await context.newPage();
        page.once("close", () => {
          finishResolver?.();
        });

        await page.goto(`${mux.origin}/__fmv_recorder__`, {
          waitUntil: "domcontentloaded",
          timeout: 45_000,
        });
        const frameHandle = await page.waitForSelector("#fmv-target-frame", {
          timeout: 15_000,
        });
        const targetFrame = await frameHandle.contentFrame();
        if (!targetFrame) {
          throw new Error("MODE_A_IFRAME_MISSING: could not attach to #fmv-target-frame.");
        }
        await targetFrame.waitForLoadState("domcontentloaded").catch(() => {});

        const bridge = createPlaywrightTrustedClickBridge(page, targetFrame);
        const host = new FullmagRecorderSessionHost({
          apiBaseUrl: mux.origin,
          fetchImpl: options.fetchImpl,
          ...bridge,
          onSnapshotChange: (snap) => enqueueHubDraftPatch(snap),
        });
        hostRef = host;

        const onFrameNavigated = (navigatedFrame: unknown): void => {
          if (navigatedFrame === targetFrame && hostRef) {
            const reinjectScript = buildInjectedRecorderAgentScript({
              sealModifier: hostRef.getSealModifier(),
              backgroundTracking: hostRef.getBackgroundTracking(),
            });
            void targetFrame.evaluate(reinjectScript).catch(() => {});
          }
        };
        page.on("framenavigated", onFrameNavigated as any);

        const attached = await host.attachPlaywrightTarget(page, targetFrame);
        try {
          await finishedPromise;
        } finally {
          page.off("framenavigated", onFrameNavigated as any);
          attached.detach();
        }

        await saveCurrentRecording(true);
      } finally {
        await browser.close().catch(() => {});
      }
    }

    return {
      ok: true,
      scenario_id: scenarioId,
      mux_origin: mux.origin,
      stages_count: hostRef?.getStages().length ?? 0,
      ui_seed: hostRef?.getAutoSeed() ?? null,
      offline_dir: offlineDir,
      recorder_session_id: recorderSessionId,
      saved_version_id: savedVersionId,
    };
  } finally {
    await closeHubSessionIfOpen();
    await mux.close();
  }
}

export type { ScenarioManifestV1 };
