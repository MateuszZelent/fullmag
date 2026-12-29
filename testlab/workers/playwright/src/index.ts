import { appendFileSync, readFileSync, renameSync, writeFileSync } from "node:fs";

import { expect, test as base, type CDPSession, type Locator, type Page } from "@playwright/test";
import type {
  ScenarioAssertion,
  ScenarioManifestV1,
  UiLocator,
} from "@testlab/contracts";

export interface ObservedAssertionLogEntry {
  readonly assertion_id: string;
  readonly producer_id: "runner-ui-observer";
  readonly target_execution_id: string | null;
  readonly kind: ScenarioAssertion["kind"];
  readonly artifact_path: string | null;
  readonly artifact_sha256: string | null;
  readonly reference_id: string | null;
  readonly expected: unknown;
  readonly observed: unknown;
  readonly deviation: Record<string, unknown> | null;
  readonly passed: boolean;
  readonly observed_at: string;
}

export interface LabFixture {
  readonly sessionId: string;
  readonly manifest: ScenarioManifestV1;
  check(assertionId: string): Promise<void>;
}

function loadPinnedManifest(): ScenarioManifestV1 {
  const manifestPath = process.env.TESTLAB_MANIFEST_JSON_PATH;
  if (!manifestPath) {
    throw new Error("TESTLAB_MANIFEST_JSON_PATH is not set by runner-ui supervisor.");
  }
  return JSON.parse(readFileSync(manifestPath, "utf8")) as ScenarioManifestV1;
}

function appendObserverEntry(entry: ObservedAssertionLogEntry): void {
  const logPath = process.env.TESTLAB_OBSERVER_LOG_PATH;
  if (!logPath) {
    throw new Error("TESTLAB_OBSERVER_LOG_PATH is not set by runner-ui supervisor.");
  }
  appendFileSync(logPath, `${JSON.stringify(entry)}\n`, "utf8");
}

function appendLiveAction(entry: {
  step?: string | null;
  action: string;
  stream?: "step" | "system" | "stderr";
}): void {
  const actionLogPath = process.env.TESTLAB_LIVE_ACTION_LOG_PATH;
  if (!actionLogPath) return;
  try {
    appendFileSync(
      actionLogPath,
      `${JSON.stringify({ ...entry, ts: new Date().toISOString() })}\n`,
      "utf8",
    );
  } catch {
    // Non-fatal live telemetry log.
  }
}

function writeAtomicLiveFrame(
  framePath: string,
  jpegBase64: string,
  meta: {
    url: string | null;
    activeStep: string | null;
    activeAction: string | null;
    width?: number | null;
    height?: number | null;
  },
): void {
  try {
    const tmpImg = `${framePath}.tmp`;
    writeFileSync(tmpImg, Buffer.from(jpegBase64, "base64"));
    renameSync(tmpImg, framePath);
    const tmpMeta = `${framePath}.meta.tmp`;
    writeFileSync(
      tmpMeta,
      JSON.stringify({
        url: meta.url,
        active_step: meta.activeStep,
        active_action: meta.activeAction,
        width: meta.width ?? null,
        height: meta.height ?? null,
        captured_at: new Date().toISOString(),
      }),
      "utf8",
    );
    renameSync(tmpMeta, `${framePath}.meta.json`);
  } catch {
    // Best-effort live preview write.
  }
}

const HIGHLIGHT_INIT_SCRIPT = `
(() => {
  if (window.__testlabOverlayInstalled) return;
  window.__testlabOverlayInstalled = true;
  const ensureBox = () => {
    let box = document.getElementById("__testlab_hl_box");
    if (!box && document.documentElement) {
      box = document.createElement("div");
      box.id = "__testlab_hl_box";
      box.setAttribute("aria-hidden", "true");
      box.setAttribute("data-testlab-overlay", "true");
      box.style.cssText =
        "position:fixed;pointer-events:none;z-index:2147483647;border:2px solid #38bdf8;background:rgba(56,189,248,0.14);border-radius:6px;box-shadow:0 0 0 3px rgba(56,189,248,0.25);transition:all 120ms ease;display:none;";
      const tag = document.createElement("div");
      tag.id = "__testlab_hl_tag";
      tag.style.cssText =
        "position:absolute;top:-22px;left:0;padding:1px 6px;border-radius:4px;background:#0f172a;color:#38bdf8;font:600 11px/16px ui-monospace,SFMono-Regular,monospace;white-space:nowrap;border:1px solid rgba(56,189,248,0.5);";
      box.appendChild(tag);
      document.documentElement.appendChild(box);
    }
    return box;
  };
  let hideTimer = null;
  window.__testlabHighlightElement = (el, label, tone) => {
    try {
      if (!el || typeof el.getBoundingClientRect !== "function") return;
      const rect = el.getBoundingClientRect();
      const box = ensureBox();
      if (!box || rect.width === 0 && rect.height === 0) return;
      const color = tone === "pass" ? "#22c55e" : tone === "fail" ? "#ef4444" : "#38bdf8";
      box.style.display = "block";
      box.style.left = Math.max(0, rect.left - 3) + "px";
      box.style.top = Math.max(0, rect.top - 3) + "px";
      box.style.width = (rect.width + 6) + "px";
      box.style.height = (rect.height + 6) + "px";
      box.style.borderColor = color;
      box.style.background = tone === "pass" ? "rgba(34,197,94,0.14)" : tone === "fail" ? "rgba(239,68,68,0.16)" : "rgba(56,189,248,0.14)";
      const tag = document.getElementById("__testlab_hl_tag");
      if (tag) {
        tag.textContent = label || "TestLab";
        tag.style.color = color;
        tag.style.borderColor = color;
      }
      if (hideTimer) clearTimeout(hideTimer);
      hideTimer = setTimeout(() => { box.style.display = "none"; }, 1800);
    } catch {}
  };
  window.addEventListener("pointerdown", (ev) => {
    const target = ev.target;
    if (target && target instanceof Element) {
      const tid = target.getAttribute("data-testid");
      const label = tid ? "click [data-testid=" + tid + "]" : "click <" + target.tagName.toLowerCase() + ">";
      window.__testlabHighlightElement(target, label, "action");
    }
  }, true);
})();
`;

function resolveLocator(page: Page, locator: UiLocator): Locator {
  if ("test_id" in locator) {
    return page.getByTestId(locator.test_id);
  }
  return page.getByRole(
    locator.role as Parameters<Page["getByRole"]>[0],
    locator.name ? { name: locator.name } : undefined,
  );
}

async function waitForObservedSolver(
  observerBaseUrl: string,
  sessionId: string,
  timeoutMs: number,
): Promise<{
  target_execution_id: string | null;
  status: string | null;
  resolved_profile: string | null;
}> {
  const deadline = Date.now() + timeoutMs;
  const endpoint = `${observerBaseUrl.replace(/\/+$/, "")}/api/testlab/executions/latest?session=${encodeURIComponent(sessionId)}`;
  while (Date.now() < deadline) {
    try {
      const res = await fetch(endpoint, { headers: { Accept: "application/json" } });
      if (res.ok) {
        const body = (await res.json()) as {
          execution?: {
            target_execution_id?: string | null;
            status?: string | null;
            resolved_profile?: string | null;
          } | null;
        };
        const exec = body.execution;
        if (exec && exec.target_execution_id && (exec.status === "completed" || exec.status === "failed")) {
          return {
            target_execution_id: exec.target_execution_id,
            status: exec.status,
            resolved_profile: exec.resolved_profile ?? null,
          };
        }
      }
    } catch {
      // Target observer may still be processing the compute request.
    }
    await new Promise((r) => setTimeout(r, 200));
  }
  return { target_execution_id: null, status: null, resolved_profile: null };
}

export const test = base.extend<{ lab: LabFixture }>({
  lab: async ({ page }, use) => {
    const manifest = loadPinnedManifest();
    const sessionId = process.env.TESTLAB_BROWSER_SESSION_ID ?? `sess-${Date.now()}`;
    const assertionTimeoutMs = Math.max(
      2000,
      Math.min(15_000, Number(process.env.TESTLAB_ASSERTION_TIMEOUT_MS ?? "10000")),
    );

    // Attach trusted session correlation header to browser context so the target system
    // links UI-triggered solver executions back to this exact attempt.
    await page.context().setExtraHTTPHeaders({
      "X-TestLab-Session": sessionId,
    });

    const liveFramePath = process.env.TESTLAB_LIVE_FRAME_PATH;
    let cdp: CDPSession | null = null;
    let currentStepLabel: string | null = null;
    let currentActionLabel: string | null = "Inicjalizacja przeglądarki Chromium";
    let lastFrameWrittenAt = 0;

    const captureSnapshotNow = async (actionLabel: string): Promise<void> => {
      currentActionLabel = actionLabel;
      if (!liveFramePath || !cdp) return;
      try {
        const shot = (await cdp.send("Page.captureScreenshot", {
          format: "jpeg",
          quality: 68,
        })) as { data?: string };
        if (shot?.data) {
          lastFrameWrittenAt = Date.now();
          writeAtomicLiveFrame(liveFramePath, shot.data, {
            url: page.url() || null,
            activeStep: currentStepLabel,
            activeAction: currentActionLabel,
          });
        }
      } catch {
        // Page may be navigating or closing.
      }
    };

    if (liveFramePath) {
      await page.addInitScript(HIGHLIGHT_INIT_SCRIPT).catch(() => {});
      page.on("framenavigated", (frame) => {
        if (frame === page.mainFrame()) {
          currentActionLabel = `Nawigacja → ${frame.url()}`;
          appendLiveAction({ step: currentStepLabel, action: currentActionLabel, stream: "step" });
        }
      });
      try {
        cdp = await page.context().newCDPSession(page);
        cdp.on("Page.screencastFrame", (ev: {
          data: string;
          sessionId: number;
          metadata?: { deviceWidth?: number; deviceHeight?: number };
        }) => {
          void cdp?.send("Page.screencastFrameAck", { sessionId: ev.sessionId }).catch(() => {});
          const nowMs = Date.now();
          if (nowMs - lastFrameWrittenAt < 220) return;
          lastFrameWrittenAt = nowMs;
          writeAtomicLiveFrame(liveFramePath, ev.data, {
            url: page.url() || null,
            activeStep: currentStepLabel,
            activeAction: currentActionLabel,
            width: ev.metadata?.deviceWidth ?? null,
            height: ev.metadata?.deviceHeight ?? null,
          });
        });
        await cdp.send("Page.startScreencast", {
          format: "jpeg",
          quality: 68,
          maxWidth: 1920,
          maxHeight: 1080,
          everyNthFrame: 1,
        });
      } catch {
        cdp = null;
      }
    }

    const highlightLocator = async (
      loc: Locator,
      label: string,
      tone: "action" | "pass" | "fail",
    ): Promise<void> => {
      if (!liveFramePath) return;
      try {
        await loc.first().evaluate(
          (el: unknown, args: { label: string; tone: string }) => {
            const win = globalThis as unknown as {
              __testlabHighlightElement?: (e: unknown, l: string, t: string) => void;
            };
            win.__testlabHighlightElement?.(el, args.label, args.tone);
          },
          { label, tone },
          { timeout: 400 },
        );
      } catch {
        // Element may be hidden or detached; never stall test teardown.
      }
    };

    const assertionsById = new Map<string, ScenarioAssertion>(
      manifest.assertions.map((a) => [a.assertion_id, a]),
    );

    const lab: LabFixture = {
      sessionId,
      manifest,
      async check(assertionId: string): Promise<void> {
        const assertion = assertionsById.get(assertionId);
        if (!assertion) {
          throw new Error(
            `Asercja '${assertionId}' nie istnieje w przypiętym manifeście scenariusza '${manifest.scenario_id}'.`,
          );
        }

        const stepLabel = assertion.step_id ?? "solve";
        currentStepLabel = stepLabel;
        currentActionLabel = `Sprawdzanie asercji ${assertion.assertion_id} (${assertion.kind})`;
        appendLiveAction({
          step: stepLabel,
          action: `[${stepLabel}] Sprawdzanie asercji ${assertion.assertion_id} (${assertion.kind})...`,
          stream: "step",
        });

        const now = new Date().toISOString();

        if (assertion.kind === "ui.visible") {
          const loc = resolveLocator(page, assertion.locator);
          let passed = false;
          let observed = false;
          try {
            if (assertion.expected) {
              await expect(loc).toBeVisible({ timeout: assertionTimeoutMs });
              observed = true;
              passed = true;
            } else {
              await expect(loc).toBeHidden({ timeout: assertionTimeoutMs });
              observed = false;
              passed = true;
            }
          } catch {
            observed = await loc.isVisible().catch(() => false);
            passed = observed === assertion.expected;
          }

          await highlightLocator(
            loc,
            `${passed ? "✓" : "✗"} ${assertion.assertion_id}: ui.visible=${String(observed)}`,
            passed ? "pass" : "fail",
          );
          await captureSnapshotNow(
            `${passed ? "✓" : "✗"} ${assertion.assertion_id} (ui.visible → ${String(observed)})`,
          );
          appendLiveAction({
            step: assertion.step_id,
            action: `${passed ? "✓ PASS" : "✗ FAIL"} ${assertion.assertion_id} (ui.visible): oczekiwano=${String(assertion.expected)}, zaobserwowano=${String(observed)}`,
            stream: passed ? "step" : "stderr",
          });

          appendObserverEntry({
            assertion_id: assertion.assertion_id,
            producer_id: "runner-ui-observer",
            target_execution_id: null,
            kind: assertion.kind,
            artifact_path: null,
            artifact_sha256: null,
            reference_id: null,
            expected: assertion.expected,
            observed,
            deviation: passed ? null : { reason: "VISIBILITY_MISMATCH" },
            passed,
            observed_at: now,
          });

          if (!passed) {
            throw new Error(
              `Asercja ${assertion.assertion_id} (ui.visible) niezaliczona: oczekiwano ${String(assertion.expected)}, zaobserwowano ${String(observed)}.`,
            );
          }
          return;
        }

        if (assertion.kind === "ui.text") {
          const loc = resolveLocator(page, assertion.locator);
          let passed = false;
          let observed = "";
          try {
            await expect(loc).toContainText(assertion.expected, { timeout: assertionTimeoutMs });
            observed = ((await loc.textContent()) ?? "").trim();
            passed = true;
          } catch {
            observed = ((await loc.textContent().catch(() => "")) ?? "").trim();
            passed = observed.includes(assertion.expected);
          }

          await highlightLocator(
            loc,
            `${passed ? "✓" : "✗"} ${assertion.assertion_id}: ui.text`,
            passed ? "pass" : "fail",
          );
          await captureSnapshotNow(
            `${passed ? "✓" : "✗"} ${assertion.assertion_id} (ui.text → "${observed.slice(0, 48)}")`,
          );
          appendLiveAction({
            step: assertion.step_id,
            action: `${passed ? "✓ PASS" : "✗ FAIL"} ${assertion.assertion_id} (ui.text): oczekiwano="${assertion.expected}", zaobserwowano="${observed.slice(0, 120)}"`,
            stream: passed ? "step" : "stderr",
          });

          appendObserverEntry({
            assertion_id: assertion.assertion_id,
            producer_id: "runner-ui-observer",
            target_execution_id: null,
            kind: assertion.kind,
            artifact_path: null,
            artifact_sha256: null,
            reference_id: null,
            expected: assertion.expected,
            observed,
            deviation: passed ? null : { reason: "TEXT_MISMATCH" },
            passed,
            observed_at: now,
          });

          if (!passed) {
            throw new Error(
              `Asercja ${assertion.assertion_id} (ui.text) niezaliczona: oczekiwano '${assertion.expected}', zaobserwowano '${observed}'.`,
            );
          }
          return;
        }

        if (assertion.kind === "ui.value") {
          const loc = resolveLocator(page, assertion.locator);
          const expectedStr = String(assertion.expected);
          let passed = false;
          let observed = "";
          try {
            await expect(loc).toHaveValue(expectedStr, { timeout: assertionTimeoutMs });
            observed = await loc.inputValue();
            passed = true;
          } catch {
            observed = await loc.inputValue().catch(() => "");
            passed = observed === expectedStr;
          }

          await highlightLocator(
            loc,
            `${passed ? "✓" : "✗"} ${assertion.assertion_id}: ui.value=${observed}`,
            passed ? "pass" : "fail",
          );
          await captureSnapshotNow(
            `${passed ? "✓" : "✗"} ${assertion.assertion_id} (ui.value → "${observed}")`,
          );
          appendLiveAction({
            step: assertion.step_id,
            action: `${passed ? "✓ PASS" : "✗ FAIL"} ${assertion.assertion_id} (ui.value): oczekiwano="${expectedStr}", zaobserwowano="${observed}"`,
            stream: passed ? "step" : "stderr",
          });

          appendObserverEntry({
            assertion_id: assertion.assertion_id,
            producer_id: "runner-ui-observer",
            target_execution_id: null,
            kind: assertion.kind,
            artifact_path: null,
            artifact_sha256: null,
            reference_id: null,
            expected: assertion.expected,
            observed,
            deviation: passed ? null : { reason: "VALUE_MISMATCH" },
            passed,
            observed_at: now,
          });

          if (!passed) {
            throw new Error(
              `Asercja ${assertion.assertion_id} (ui.value) niezaliczona: oczekiwano '${expectedStr}', zaobserwowano '${observed}'.`,
            );
          }
          return;
        }

        if (assertion.kind === "solver.completed") {
          const observerUrl = process.env.TESTLAB_TARGET_OBSERVER_URL;
          if (!observerUrl) {
            // Supervisor will resolve solver linkage independently after spec finishes.
            return;
          }
          const observedSolver = await waitForObservedSolver(
            observerUrl,
            sessionId,
            assertionTimeoutMs,
          );
          if (!observedSolver.target_execution_id) {
            // Do not forge evidence; runner-ui supervisor & portal will record MISSING_TARGET_EXECUTION_ID -> incomplete.
            return;
          }
          const profileOk =
            !assertion.expected_profile ||
            observedSolver.resolved_profile === assertion.expected_profile;
          const passed = observedSolver.status === "completed" && profileOk;
          appendLiveAction({
            step: assertion.step_id,
            action: `${passed ? "✓ PASS" : "✗ FAIL"} ${assertion.assertion_id} (solver.completed): exec=${observedSolver.target_execution_id}, status=${observedSolver.status}, profile=${observedSolver.resolved_profile ?? "—"}`,
            stream: passed ? "step" : "stderr",
          });
          await captureSnapshotNow(
            `${passed ? "✓" : "✗"} ${assertion.assertion_id} (solver ${observedSolver.status})`,
          );
          appendObserverEntry({
            assertion_id: assertion.assertion_id,
            producer_id: "runner-ui-observer",
            target_execution_id: observedSolver.target_execution_id,
            kind: "solver.completed",
            artifact_path: null,
            artifact_sha256: null,
            reference_id: null,
            expected: {
              completed: true,
              ...(assertion.expected_profile ? { profile: assertion.expected_profile } : {}),
            },
            observed: observedSolver,
            deviation: passed ? null : { reason: "SOLVER_STATUS_OR_PROFILE_MISMATCH" },
            passed,
            observed_at: now,
          });
          return;
        }
      },
    };

    try {
      await use(lab);
    } finally {
      await captureSnapshotNow("Stan końcowy widoku przeglądarki");
      if (cdp) {
        await cdp.send("Page.stopScreencast").catch(() => {});
        await cdp.detach().catch(() => {});
      }
    }
  },
});

export { expect };

export {
  computePngCrc32,
  cropPngRgba,
  decodePngRgba,
  encodePngRgba,
  type DecodedPngImage,
} from "./guardian/pngCodec.js";
export {
  classifyGlassTextContrast,
  computeContrastRatio,
  computeGlassWorstCaseContrast,
  computeRelativeLuminance,
  GUARDIAN_WCAG_AXE_RULES,
  runContrastAndGlassEngine,
  sampleGlassContrastFromDecodedImage,
  sampleGlassContrastFromPng,
  type ContrastEngineContext,
  type GlassTextAuditTarget,
  type SampledGlassContrastResult,
} from "./guardian/contrastGlass.js";
export {
  detectCorruptedTextValue,
  detectSiblingAabbCollisions,
  evaluateOverflowElement,
  evaluateTextCollisionSnapshot,
  type CorruptedTextCandidate,
  type OverflowElementCandidate,
  type OverflowElementEvaluationInput,
  type SiblingAabbCollision,
  type SiblingControlBox,
  type TextCollisionAuditSnapshot,
  type TextCollisionEngineContext,
} from "./guardian/textCollision.js";
export {
  evaluateLayoutOcclusionSnapshot,
  type InteractiveControlLayoutEntry,
  type LandmarkGeometryEntry,
  type LayoutOcclusionAuditSnapshot,
  type LayoutOcclusionEngineContext,
} from "./guardian/layoutOcclusion.js";
export {
  computeCanvasLuminanceEntropyBits,
  evaluateFrameTimeBudget,
  evaluateViewportHealthSnapshot,
  type FrameTimeBudgetEvaluation,
  type ScientificChartHealthEntry,
  type ViewportHealthAuditSnapshot,
  type ViewportHealthEngineContext,
  type WebGlHealthProbeSnapshot,
} from "./guardian/viewportHealth.js";
export {
  filterUnexpectedHttpErrors,
  RuntimeHygieneCollector,
  type FilterUnexpectedHttpErrorsOptions,
  type ObservedHttpErrorEvent,
  type RuntimeHygieneAttachOptions,
  type RuntimeHygieneEngineContext,
} from "./guardian/runtimeHygiene.js";
export { renderGuardianHeatmapPng } from "./guardian/heatmapOverlay.js";
export {
  DEFAULT_GUARDIAN_MATRIX_THEMES,
  DEFAULT_GUARDIAN_MATRIX_VIEWPORTS,
  GuardianSuite,
  isFrameTarget,
  parseViewportSpec,
  resolveTargetScreenshotClip,
  type GuardianSuiteRunOptions,
} from "./guardian/GuardianSuite.js";
export {
  buildLocatorDescriptor,
  escapeRegExp,
  normalizeScopeSelector,
  quoteCssAttributeValue,
  resolveSemanticLocator,
  type LocatorDescriptor,
} from "./stages/locators.js";
export {
  attachStageMutationTracker,
  captureStageBaseline,
  checkSceneRevisionBarrier,
  computeMeshSuccessFingerprint,
  DEFAULT_MESH_BUILD_BARRIER_TIMEOUT_MS,
  DEFAULT_SIMULATION_RUN_BARRIER_TIMEOUT_MS,
  fetchStageApiV2Json,
  formatStageSessionScopeHeader,
  resolveComputeBarrierTimeoutMs,
  resolveOwnerPage,
  resolveStageApiBaseUrl,
  waitForAnimationFrames,
  waitForApiV2Barrier,
  type FetchStageApiV2Options,
  type SceneRevisionBarrierCheckInput,
  type StageBaselineSnapshot,
  type StageExecutionContext,
  type StageMutationActivityTracker,
  type StageScopeTrackerLike,
  type StageSessionScopePin,
} from "./stages/barriers.js";
export {
  commitInspectorStagedEdit,
  commitNumericDraftInput,
  evaluateUiStageAssertion,
  executeUiAction,
  executeUiStage,
  pickViewport3D,
  replaceCodeMirrorRange,
  setCodeMirrorContent,
  verifyInspectorDomRootIdentity,
  type CommitInspectorStagedEditOptions,
  type PickViewport3DInput,
} from "./stages/actions.js";
export {
  compileUiStagesToPlaywrightSpec,
  extractCustomSpecBlocks,
  type CompileUiStagesOptions,
  type CompileUiStagesResult,
  type UiStagesCompileManifestInput,
} from "./stages/compiler.js";
export type {
  GuardianCheckpointKind,
  GuardianFinding,
  GuardianReport,
  ScenarioManifestV1,
  SemanticTargetLocator,
  StageBarrierSpec,
  UiActionSpec,
  UiGuardianPolicy,
  UiSeedSpec,
  UiStageAssertionSpec,
  UiStageSpec,
} from "@testlab/contracts";
export {
  RECORDER_WIRE_PROTOCOL_VERSION,
  type BackgroundTrackingMode,
  type CapturedSealPointerDownPayload,
  type CapturedViewportPickSnapshot,
  type InjectedRecorderAgentConfig,
  type ModelDriftAlertSnapshot,
  type ObservedRecorderHttpActivity,
  type RecorderLifecycleStatus,
  type RecorderSessionSnapshot,
  type RecorderWireCommand,
  type RecorderWireEvent,
  type RecorderWorkspaceStateBundle,
  type SealActionKindHint,
  type SealModifier,
} from "./recorder/protocol.js";
export {
  buildInjectedRecorderAgentScript,
  installRecorderAgentOnWindow,
  type InstalledRecorderAgentHandle,
} from "./recorder/injectedAgent.js";
export {
  coalesceSetupActions,
  createOpenApiV2RecorderClient,
  createPlaywrightTrustedClickBridge,
  encodeFmsFixtureWithBase64Prefix,
  FullmagRecorderSessionHost,
  inferStageBarriers,
  MAX_AUTO_SEED_FMS_BYTES,
  type CreateOpenApiV2RecorderClientOptions,
  type FullmagRecorderSessionHostOptions,
  type RecorderOpenApiV2Client,
} from "./recorder/sessionHost.js";
