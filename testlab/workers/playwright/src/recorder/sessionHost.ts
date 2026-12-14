import { createHash } from "node:crypto";

import type { Frame, Page } from "@playwright/test";
import type {
  GuardianCheckpointKind,
  GuardianReport,
  SemanticTargetLocator,
  StageBarrierSpec,
  UiActionSpec,
  UiSeedSpec,
  UiStageSpec,
  Viewport3DCameraSnapshot,
} from "@testlab/contracts";

import { isFrameTarget, resolveTargetScreenshotClip } from "../guardian/GuardianSuite.js";
import {
  formatStageSessionScopeHeader,
  type StageSessionScopePin,
} from "../stages/barriers.js";
import { buildInjectedRecorderAgentScript } from "./injectedAgent.js";
import {
  RECORDER_WIRE_PROTOCOL_VERSION,
  type BackgroundTrackingMode,
  type CapturedSealPointerDownPayload,
  type ModelDriftAlertSnapshot,
  type ObservedRecorderHttpActivity,
  type RecorderLifecycleStatus,
  type RecorderSessionSnapshot,
  type RecorderWireCommand,
  type RecorderWireEvent,
  type RecorderWorkspaceStateBundle,
  type SealModifier,
} from "./protocol.js";

export const MAX_AUTO_SEED_FMS_BYTES = 64 * 1024 * 1024; // 64 MiB (Spec §3.2.A)

export interface RecorderOpenApiV2Client {
  getCurrentSession?(): Promise<Record<string, unknown> | null>;
  getLatestSuccessfulMeshBuild?(): Promise<Record<string, unknown> | null>;
  getCurrentRun?(): Promise<Record<string, unknown> | null>;
  exportSessionFmsBase64?(): Promise<string>;
  getModelScript?(): Promise<string>;
  getModelScene?(): Promise<Record<string, unknown>>;
  getWorkspaceBundle?(): Promise<RecorderWorkspaceStateBundle>;
  createDriftCheckpoint?(): Promise<string | null>;
  restoreDriftCheckpoint?(checkpointId: string): Promise<void>;
  stopActiveRunIfAny?(): Promise<void>;
  restorePairedSceneAndScript?(
    scene: Record<string, unknown>,
    script: string,
  ): Promise<void>;
}

export interface CreateOpenApiV2RecorderClientOptions {
  readonly apiBaseUrl: string;
  readonly authToken?: string | null;
  readonly authoringPin?: string | null;
  readonly fetchImpl?: typeof fetch;
  readonly readCameraSnapshot?: () => Promise<Viewport3DCameraSnapshot | null>;
  readonly readLocalStorageSnapshot?: () => Promise<Readonly<Record<string, string>>>;
  readonly stopPollIntervalMs?: number;
  readonly stopTimeoutMs?: number;
}

export interface FullmagRecorderSessionHostOptions {
  readonly apiClient?: RecorderOpenApiV2Client;
  readonly apiBaseUrl?: string;
  readonly authToken?: string | null;
  readonly authoringPin?: string | null;
  readonly fetchImpl?: typeof fetch;
  readonly armOneShotTrustedPointerPassthrough: () => Promise<void>;
  readonly dispatchTrustedClick: (
    clientX: number,
    clientY: number,
    modifiers: number,
  ) => Promise<void>;
  readonly syncInjectedAgentConfig?: (config: {
    readonly sealModifier: SealModifier;
    readonly backgroundTracking: BackgroundTrackingMode;
  }) => Promise<void>;
  readonly initialSealModifier?: SealModifier;
  readonly initialBackgroundTracking?: BackgroundTrackingMode;
  readonly defaultGuardianCheckpoint?: GuardianCheckpointKind;
  readonly quietWindowMs?: number;
  readonly maxQuietWaitMs?: number;
  readonly onSnapshotChange?: (snapshot: RecorderSessionSnapshot) => void;
  readonly onWireEvent?: (event: RecorderWireEvent) => void;
}

interface DriftBaselineSnapshot {
  readonly scene: Record<string, unknown>;
  readonly sceneRevision: number;
  readonly script: string;
  readonly checkpointId: string | null;
}

function sha256Hex(text: string): string {
  return createHash("sha256").update(text, "utf8").digest("hex");
}

function asRecord(value: unknown): Record<string, unknown> | null {
  if (!value || typeof value !== "object" || Array.isArray(value)) {
    return null;
  }
  return value as Record<string, unknown>;
}

function extractSceneRevisionNumber(scene: Record<string, unknown> | null | undefined): number {
  if (!scene) return 0;
  if (typeof scene.revision === "number" && Number.isFinite(scene.revision)) {
    return scene.revision;
  }
  if (typeof scene.scene_revision === "number" && Number.isFinite(scene.scene_revision)) {
    return scene.scene_revision;
  }
  return 0;
}

/**
 * Normalizes a Base64 `.fms` archive into the `"base64:<payload>"` package fixture
 * encoding contract (`Ruling P3-R5`, consumed by `decodeFmsFixtureToBase64` in `session-seeder.ts`).
 */
export function encodeFmsFixtureWithBase64Prefix(rawBase64OrPrefixed: string): {
  readonly cleanBase64: string;
  readonly fixtureContent: string;
  readonly decodedByteLength: number;
} {
  const trimmed = rawBase64OrPrefixed.trim();
  const cleanBase64 = trimmed.startsWith("base64:") ? trimmed.slice(7).trim() : trimmed;
  const decoded = Buffer.from(cleanBase64, "base64");
  if (decoded.byteLength > MAX_AUTO_SEED_FMS_BYTES) {
    throw new Error(
      `AUTO_SEED_FMS_TOO_LARGE: exported .fms archive is ${decoded.byteLength} bytes, exceeding 64 MiB limit.`,
    );
  }
  return {
    cleanBase64,
    fixtureContent: `base64:${cleanBase64}`,
    decodedByteLength: decoded.byteLength,
  };
}

function serializeCanonicalLocatorKey(locator: SemanticTargetLocator | undefined): string {
  if (!locator) return "<none>";
  const scope = locator.scope?.trim() || "";
  switch (locator.strategy) {
    case "action_id":
      return `action_id|${scope}|${locator.action_id}`;
    case "command_id":
      return `command_id|${scope}|${locator.command_id}`;
    case "scene_node":
      return `scene_node|${scope}|${locator.node_id ?? ""}|${locator.label ?? ""}|${locator.node_kind ?? ""}`;
    case "scoped_testid":
      return `scoped_testid|${scope}|${locator.slot ?? ""}|${locator.testid}`;
    case "aria_role":
      return `aria_role|${scope}|${locator.role}|${locator.name ?? ""}|${String(locator.exact ?? "")}`;
    case "form_label":
      return `form_label|${scope}|${locator.label}|${String(locator.exact ?? "")}`;
    case "css_fallback":
      return `css_fallback|${scope}|${locator.selector}`;
  }
}

function normalizeCodeMirrorSlot(slot?: string): string {
  const trimmed = typeof slot === "string" ? slot.trim() : "";
  return trimmed || "script-editor";
}

/**
 * Deterministically coalesces preparatory UI interactions between stage seals:
 * - Consecutive `numeric_draft_typing` + `numeric_commit` on the same target -> single `numeric_commit`
 * - Consecutive CodeMirror 6 edits (`codemirror_set` / `codemirror_set_doc` / `codemirror_replace_range` superseded by full set) on the same slot -> single `codemirror_set`
 * - Consecutive `fill_text` on the same target (without intermediate submit_key) -> single `fill_text`
 * - Consecutive `viewport3d_orbit` movements -> single `viewport3d_orbit` with final `camera_pose` and accumulated `delta_px`
 */
export function coalesceSetupActions(actions: readonly UiActionSpec[]): UiActionSpec[] {
  const out: UiActionSpec[] = [];

  for (const action of actions) {
    const prev = out[out.length - 1];

    if (action.kind === "numeric_draft_typing") {
      if (
        prev &&
        prev.kind === "numeric_draft_typing" &&
        serializeCanonicalLocatorKey(prev.target) === serializeCanonicalLocatorKey(action.target)
      ) {
        out[out.length - 1] = action;
        continue;
      }
      out.push(action);
      continue;
    }

    if (action.kind === "numeric_commit") {
      const targetKey = serializeCanonicalLocatorKey(action.target);
      while (out.length > 0) {
        const tail = out[out.length - 1]!;
        if (
          (tail.kind === "numeric_draft_typing" || tail.kind === "numeric_commit") &&
          serializeCanonicalLocatorKey(tail.target) === targetKey
        ) {
          out.pop();
        } else {
          break;
        }
      }
      out.push(action);
      continue;
    }

    if (action.kind === "codemirror_set" || action.kind === "codemirror_set_doc") {
      const slot = normalizeCodeMirrorSlot(action.slot);
      const targetKey = serializeCanonicalLocatorKey(action.target);
      let collapsedAny = false;
      let inheritedSlot = action.slot;
      let inheritedTarget = action.target;

      while (out.length > 0) {
        const tail = out[out.length - 1]!;
        if (
          (tail.kind === "codemirror_set" ||
            tail.kind === "codemirror_set_doc" ||
            tail.kind === "codemirror_replace_range") &&
          normalizeCodeMirrorSlot(tail.slot) === slot &&
          serializeCanonicalLocatorKey(tail.target) === targetKey
        ) {
          inheritedSlot = inheritedSlot ?? tail.slot;
          inheritedTarget = inheritedTarget ?? tail.target;
          out.pop();
          collapsedAny = true;
        } else {
          break;
        }
      }

      if (collapsedAny || action.kind === "codemirror_set") {
        out.push({
          kind: "codemirror_set",
          ...(inheritedSlot ? { slot: inheritedSlot } : {}),
          ...(inheritedTarget ? { target: inheritedTarget } : {}),
          text: action.text,
        });
      } else {
        out.push(action);
      }
      continue;
    }

    if (action.kind === "fill_text") {
      if (
        prev &&
        prev.kind === "fill_text" &&
        !prev.submit_key &&
        serializeCanonicalLocatorKey(prev.target) === serializeCanonicalLocatorKey(action.target)
      ) {
        out[out.length - 1] = action;
        continue;
      }
      out.push(action);
      continue;
    }

    if (action.kind === "viewport3d_orbit") {
      if (
        prev &&
        prev.kind === "viewport3d_orbit" &&
        serializeCanonicalLocatorKey(prev.target) === serializeCanonicalLocatorKey(action.target)
      ) {
        const hasDelta = Boolean(prev.delta_px || action.delta_px);
        const summedDelta: readonly [number, number] | undefined = hasDelta
          ? [
              (prev.delta_px?.[0] ?? 0) + (action.delta_px?.[0] ?? 0),
              (prev.delta_px?.[1] ?? 0) + (action.delta_px?.[1] ?? 0),
            ]
          : undefined;
        out[out.length - 1] = {
          kind: "viewport3d_orbit",
          ...(action.target ?? prev.target ? { target: action.target ?? prev.target } : {}),
          camera_pose: action.camera_pose,
          ...(summedDelta ? { delta_px: summedDelta } : {}),
        };
        continue;
      }
      out.push(action);
      continue;
    }

    if (action.kind === "select_option") {
      if (
        prev &&
        prev.kind === "select_option" &&
        serializeCanonicalLocatorKey(prev.target) === serializeCanonicalLocatorKey(action.target) &&
        prev.option_value === action.option_value &&
        prev.option_label === action.option_label
      ) {
        continue;
      }
      out.push(action);
      continue;
    }

    out.push(action);
  }

  return out;
}

/**
 * Default OpenAPI v2 adapter matching real `crates/fullmag-api` payloads and
 * canonical 3-part `x-fullmag-session-scope` fencing (`session`, `epoch`, `request_scope_epoch`).
 */
export function createOpenApiV2RecorderClient(
  options: CreateOpenApiV2RecorderClientOptions,
): RecorderOpenApiV2Client {
  const baseUrl = options.apiBaseUrl.trim().replace(/\/+$/, "");
  const fetchFn = options.fetchImpl ?? globalThis.fetch;
  let cachedPin: StageSessionScopePin | null = null;
  let lastKnownScriptRevision: number | null = null;

  function buildHeaders(
    pin: StageSessionScopePin | null,
    withJsonBody = false,
    withAuthoringPin = false,
  ): Record<string, string> {
    const headers: Record<string, string> = {
      Accept: "application/json",
    };
    if (options.authToken && options.authToken.trim().length > 0) {
      headers.Authorization = `Bearer ${options.authToken.trim()}`;
    }
    if (pin) {
      headers["x-fullmag-session-scope"] = formatStageSessionScopeHeader(pin);
    }
    if (withJsonBody) {
      headers["Content-Type"] = "application/json";
    }
    if (withAuthoringPin) {
      const effectiveAuthoringPin =
        options.authoringPin ?? process.env.FULLMAG_SCRIPT_AUTHORING_PIN ?? null;
      if (effectiveAuthoringPin && effectiveAuthoringPin.trim().length > 0) {
        headers["x-fullmag-authoring-pin"] = effectiveAuthoringPin.trim();
      }
    }
    return headers;
  }

  async function refreshScopePin(): Promise<StageSessionScopePin | null> {
    const res = await fetchFn(`${baseUrl}/v2/sessions/current/status`, {
      method: "GET",
      headers: buildHeaders(null),
    });
    if (res.status === 404) {
      cachedPin = null;
      return null;
    }
    if (!res.ok) {
      return null;
    }
    const text = await res.text();
    const body = text.trim() ? asRecord(JSON.parse(text)) : null;
    const rawSess = asRecord(body?.session);
    if (!rawSess || typeof rawSess.session_id !== "string" || !rawSess.session_id.trim()) {
      cachedPin = null;
      return null;
    }
    const sessionEpoch =
      rawSess.session_epoch !== undefined && rawSess.session_epoch !== null
        ? String(rawSess.session_epoch)
        : "1";
    const requestScopeEpoch =
      typeof rawSess.request_scope_epoch === "string" &&
      rawSess.request_scope_epoch.trim().length > 0
        ? rawSess.request_scope_epoch.trim()
        : `local:${sessionEpoch}`;
    cachedPin = {
      session_id: rawSess.session_id.trim(),
      session_epoch: sessionEpoch,
      request_scope_epoch: requestScopeEpoch,
    };
    return cachedPin;
  }

  async function requestApiV2<T = Record<string, unknown>>(
    method: "GET" | "POST" | "PUT" | "PATCH" | "DELETE",
    route: string,
    reqOptions?: {
      readonly body?: unknown;
      readonly requireScope?: boolean;
      readonly withAuthoringPin?: boolean;
    },
  ): Promise<{ readonly status: number; readonly data: T | null }> {
    const requireScope = reqOptions?.requireScope !== false;
    let pin = cachedPin;
    if (requireScope && !pin) {
      pin = await refreshScopePin();
    }
    const hasBody = reqOptions?.body !== undefined;
    const serializedBody = hasBody ? JSON.stringify(reqOptions!.body) : undefined;

    let res = await fetchFn(`${baseUrl}${route}`, {
      method,
      headers: buildHeaders(
        requireScope ? pin : null,
        hasBody,
        Boolean(reqOptions?.withAuthoringPin),
      ),
      ...(serializedBody !== undefined ? { body: serializedBody } : {}),
    });

    if (requireScope && (res.status === 409 || res.status === 400)) {
      const refreshed = await refreshScopePin();
      if (refreshed) {
        res = await fetchFn(`${baseUrl}${route}`, {
          method,
          headers: buildHeaders(
            refreshed,
            hasBody,
            Boolean(reqOptions?.withAuthoringPin),
          ),
          ...(serializedBody !== undefined ? { body: serializedBody } : {}),
        });
      }
    }

    const text = await res.text();
    if (!res.ok) {
      return { status: res.status, data: null };
    }
    if (!text.trim()) {
      return { status: res.status, data: null };
    }
    return { status: res.status, data: JSON.parse(text) as T };
  }

  return {
    async getCurrentSession(): Promise<Record<string, unknown> | null> {
      const res = await requestApiV2<Record<string, unknown>>(
        "GET",
        "/v2/sessions/current",
        { requireScope: false },
      );
      if (res.status === 404 || !res.data) {
        cachedPin = null;
        return null;
      }
      await refreshScopePin();
      return res.data;
    },

    async getLatestSuccessfulMeshBuild(): Promise<Record<string, unknown> | null> {
      const res = await requestApiV2<Record<string, unknown>>(
        "GET",
        "/v2/sessions/current/meshing/builds/latest-successful",
      );
      if (res.status === 404 || !res.data) {
        return null;
      }
      return res.data;
    },

    async getCurrentRun(): Promise<Record<string, unknown> | null> {
      const res = await requestApiV2<Record<string, unknown>>(
        "GET",
        "/v2/sessions/current/simulation/runs/current",
      );
      if (res.status === 200 && res.data) {
        return res.data;
      }
      // Also probe /simulation/stages/results per Spec §3.2.A for stage-only runs
      const stagesRes = await requestApiV2<Record<string, unknown>>(
        "GET",
        "/v2/sessions/current/simulation/stages/results",
      ).catch(() => ({ status: 404, data: null }));
      if (stagesRes.status === 200 && stagesRes.data) {
        const stages = Array.isArray(stagesRes.data.stages)
          ? stagesRes.data.stages
          : Array.isArray(stagesRes.data.results)
            ? stagesRes.data.results
            : [];
        if (stages.length > 0) {
          return { status: "completed", from_stages_results: true };
        }
      }
      return null;
    },

    async exportSessionFmsBase64(): Promise<string> {
      const res = await requestApiV2<{
        readonly fms_base64?: unknown;
        readonly size_bytes?: unknown;
      }>("POST", "/v2/sessions/current/persistence/exports", {
        body: { profile: "resume" },
      });
      if (res.status !== 200 || !res.data || typeof res.data.fms_base64 !== "string") {
        throw new Error(
          `Failed to export active session .fms via POST /v2/sessions/current/persistence/exports (HTTP ${res.status}).`,
        );
      }
      const checked = encodeFmsFixtureWithBase64Prefix(res.data.fms_base64);
      return checked.cleanBase64;
    },

    async getModelScript(): Promise<string> {
      const res = await requestApiV2<Record<string, unknown>>(
        "GET",
        "/v2/sessions/current/model/script",
      );
      if (res.status !== 200 || !res.data) {
        throw new Error(
          `Failed to read canonical Python script via GET /v2/sessions/current/model/script (HTTP ${res.status}).`,
        );
      }
      if (
        typeof res.data.script_revision === "number" &&
        Number.isFinite(res.data.script_revision)
      ) {
        lastKnownScriptRevision = res.data.script_revision;
      }
      return typeof res.data.source === "string" ? res.data.source : "";
    },

    async getModelScene(): Promise<Record<string, unknown>> {
      const res = await requestApiV2<Record<string, unknown>>(
        "GET",
        "/v2/sessions/current/model/scene",
      );
      if (res.status !== 200 || !res.data) {
        throw new Error(
          `Failed to read SceneResource via GET /v2/sessions/current/model/scene (HTTP ${res.status}).`,
        );
      }
      return res.data;
    },

    async getWorkspaceBundle(): Promise<RecorderWorkspaceStateBundle> {
      const [layoutRes, ribbonRes, selectionRes, vizRes, camera, localStorage] =
        await Promise.all([
          requestApiV2("GET", "/v2/sessions/current/workspace/layout").catch(() => ({
            status: 0,
            data: null,
          })),
          requestApiV2("GET", "/v2/sessions/current/workspace/ribbon").catch(() => ({
            status: 0,
            data: null,
          })),
          requestApiV2("GET", "/v2/sessions/current/workspace/selection").catch(() => ({
            status: 0,
            data: null,
          })),
          requestApiV2("GET", "/v2/sessions/current/visualization/state").catch(() => ({
            status: 0,
            data: null,
          })),
          options.readCameraSnapshot
            ? options.readCameraSnapshot().catch(() => null)
            : Promise.resolve(null),
          options.readLocalStorageSnapshot
            ? options.readLocalStorageSnapshot().catch(() => undefined)
            : Promise.resolve(undefined),
        ]);

      return {
        ...(layoutRes.data ? { layout: layoutRes.data } : {}),
        ...(ribbonRes.data ? { ribbon: ribbonRes.data } : {}),
        ...(selectionRes.data ? { selection: selectionRes.data } : {}),
        ...(vizRes.data ? { visualization: vizRes.data } : {}),
        ...(camera ? { camera } : {}),
        ...(localStorage && Object.keys(localStorage).length > 0 ? { localStorage } : {}),
      };
    },

    async createDriftCheckpoint(): Promise<string | null> {
      const res = await requestApiV2<{
        readonly checkpoint?: { readonly checkpoint_id?: unknown };
      }>("POST", "/v2/sessions/current/persistence/checkpoints", {
        body: { profile: "resume", reason: "recorder_drift_guard" },
      });
      if (res.status !== 200 || !res.data?.checkpoint) {
        // HTTP 400 ("No live magnetization to capture") or 404 is expected on unrun authoring scenes
        return null;
      }
      const id = res.data.checkpoint.checkpoint_id;
      return typeof id === "string" && id.trim().length > 0 ? id.trim() : null;
    },

    async restoreDriftCheckpoint(checkpointId: string): Promise<void> {
      const res = await requestApiV2(
        "POST",
        `/v2/sessions/current/persistence/checkpoints/${encodeURIComponent(checkpointId)}/restore`,
        {
          body: { reason: "recorder_drift_guard_revert" },
        },
      );
      if (res.status !== 200 && res.status !== 404) {
        throw new Error(
          `Failed to restore drift checkpoint '${checkpointId}' (HTTP ${res.status}).`,
        );
      }
    },

    async stopActiveRunIfAny(): Promise<void> {
      const pollIntervalMs = Math.max(5, options.stopPollIntervalMs ?? 40);
      const timeoutMs = Math.max(100, options.stopTimeoutMs ?? 15_000);

      const checkExecutionLocked = async (): Promise<boolean> => {
        const [runRes, cmdQueueRes] = await Promise.all([
          requestApiV2<Record<string, unknown>>(
            "GET",
            "/v2/sessions/current/simulation/runs/current",
          ).catch(() => ({ status: 404, data: null })),
          requestApiV2<Record<string, unknown>>(
            "GET",
            "/v2/sessions/current/simulation/commands",
          ).catch(() => ({ status: 404, data: null })),
        ]);

        const runStatus = String(runRes.data?.status ?? "").toLowerCase();
        const runIsActive =
          runStatus === "running" ||
          runStatus === "paused" ||
          runStatus === "preparing" ||
          runStatus === "starting" ||
          runStatus === "stopping" ||
          runStatus === "queued" ||
          runStatus === "accepted" ||
          runStatus === "dispatched";

        const numField = (key: string): number =>
          typeof cmdQueueRes.data?.[key] === "number" &&
          Number.isFinite(cmdQueueRes.data[key] as number)
            ? (cmdQueueRes.data[key] as number)
            : 0;

        let activeQueueCount =
          numField("pending_count") +
          numField("accepted_count") +
          numField("dispatched_count") +
          numField("running_count");

        if (activeQueueCount <= 0 && Array.isArray(cmdQueueRes.data?.commands)) {
          for (const item of cmdQueueRes.data.commands) {
            const rec = asRecord(item);
            const st = String(rec?.status ?? "").toLowerCase();
            if (
              st === "queued" ||
              st === "pending" ||
              st === "accepted" ||
              st === "dispatched" ||
              st === "preparing" ||
              st === "starting" ||
              st === "running" ||
              st === "stopping"
            ) {
              activeQueueCount += 1;
            }
          }
        }

        return runIsActive || activeQueueCount > 0;
      };

      if (!(await checkExecutionLocked())) {
        return;
      }

      const firstStopRes = await requestApiV2(
        "POST",
        "/v2/sessions/current/simulation/commands",
        {
          body: {
            kind: "stop",
            reason: "recorder_drift_guard_revert",
          },
        },
      );
      let stopAccepted = firstStopRes.status >= 200 && firstStopRes.status < 300;
      const deadline = Date.now() + timeoutMs;

      while (true) {
        if (!(await checkExecutionLocked())) {
          return;
        }
        const remaining = deadline - Date.now();
        if (remaining <= 0) {
          throw new Error(
            `STOP_RUN_TIMEOUT: active simulation run/command lock did not clear within ${timeoutMs} ms.`,
          );
        }
        if (!stopAccepted) {
          const retryStop = await requestApiV2(
            "POST",
            "/v2/sessions/current/simulation/commands",
            {
              body: {
                kind: "stop",
                reason: "recorder_drift_guard_revert",
              },
            },
          );
          stopAccepted = retryStop.status >= 200 && retryStop.status < 300;
          if (!(await checkExecutionLocked())) {
            return;
          }
        }
        await new Promise<void>((resolve) => {
          setTimeout(resolve, Math.max(1, Math.min(pollIntervalMs, deadline - Date.now())));
        });
      }
    },

    async restorePairedSceneAndScript(
      scene: Record<string, unknown>,
      script: string,
    ): Promise<void> {
      const [liveSceneRes, liveScriptRes] = await Promise.all([
        requestApiV2<Record<string, unknown>>("GET", "/v2/sessions/current/model/scene"),
        requestApiV2<Record<string, unknown>>("GET", "/v2/sessions/current/model/script"),
      ]);

      const expectedSceneRevision = extractSceneRevisionNumber(liveSceneRes.data);
      const expectedScriptRevision =
        typeof liveScriptRes.data?.script_revision === "number" &&
        Number.isFinite(liveScriptRes.data.script_revision)
          ? liveScriptRes.data.script_revision
          : lastKnownScriptRevision ?? 0;
      const targetSceneRevision = extractSceneRevisionNumber(scene);
      const appliedSourceSha256 = sha256Hex(script);

      const restoreRes = await requestApiV2(
        "POST",
        "/v2/sessions/current/model/script/restore",
        {
          withAuthoringPin: true,
          body: {
            expected_scene_revision: expectedSceneRevision,
            expected_script_revision: expectedScriptRevision,
            target_scene_revision: targetSceneRevision,
            scene_document: scene,
            applied_source: script,
            applied_source_sha256: appliedSourceSha256,
          },
        },
      );

      if (restoreRes.status === 200) {
        return;
      }

      // Fallback to PUT /v2/sessions/current/model/scene if target_scene_revision was evicted from ring buffer
      const putSceneRes = await requestApiV2("PUT", "/v2/sessions/current/model/scene", {
        body: {
          ...scene,
          revision: expectedSceneRevision,
        },
      });
      if (putSceneRes.status !== 200) {
        throw new Error(
          `Failed to restore paired scene+script (POST /model/script/restore -> HTTP ${restoreRes.status}, PUT /model/scene -> HTTP ${putSceneRes.status}).`,
        );
      }
    },
  };
}

function hasCompletedOrPresentMeshBuild(mesh: Record<string, unknown> | null): boolean {
  if (!mesh) return false;
  if (mesh.last_success !== undefined && mesh.last_success !== null) {
    return true;
  }
  if (typeof mesh.build_id === "string" && mesh.build_id.trim().length > 0) {
    const status = String(mesh.status ?? "completed").toLowerCase();
    return status !== "failed" && status !== "rejected" && status !== "cancelled";
  }
  return false;
}

function hasCompletedOrPresentSimulationRun(run: Record<string, unknown> | null): boolean {
  if (!run) return false;
  if (run.from_stages_results === true) {
    return true;
  }
  if (typeof run.run_id === "string" && run.run_id.trim().length > 0) {
    return true;
  }
  if (typeof run.status === "string") {
    const status = run.status.toLowerCase();
    return (
      status === "completed" ||
      status === "paused" ||
      status === "stopped" ||
      status === "running"
    );
  }
  return false;
}

function isInspectorApplySealTarget(
  payload: CapturedSealPointerDownPayload,
): boolean {
  if (payload.sealActionKindHint === "inspector_apply") {
    return true;
  }
  const t = payload.target;
  if (t.scope !== "#fm-inspector") {
    return false;
  }
  if (
    t.strategy === "scoped_testid" &&
    /^(?:inspector-)?apply(?:-btn|-button)?$/i.test(t.testid)
  ) {
    return true;
  }
  if (
    t.strategy === "aria_role" &&
    t.role === "button" &&
    /^apply\b/i.test(t.name ?? "")
  ) {
    return true;
  }
  return false;
}

function buildDefaultStageTitle(
  stageNumber: number,
  sealAction: UiActionSpec,
  suggestedTitle?: string,
): string {
  if (suggestedTitle && suggestedTitle.trim().length > 0) {
    return suggestedTitle.trim();
  }
  if (sealAction.kind === "inspector_apply") {
    return `Etap ${stageNumber}: Zatwierdzenie edycji w Inspectorze`;
  }
  if (sealAction.kind === "viewport3d_pick") {
    return `Etap ${stageNumber}: Wybór obiektu w Viewporcie 3D`;
  }
  if (sealAction.kind === "noop_seal") {
    return `Etap ${stageNumber}: Zamknięcie etapu`;
  }
  if ("target" in sealAction && sealAction.target) {
    const loc = sealAction.target;
    switch (loc.strategy) {
      case "action_id":
        return `Etap ${stageNumber}: Akcja ${loc.action_id}`;
      case "command_id":
        return `Etap ${stageNumber}: Komenda ${loc.command_id}`;
      case "scene_node":
        return `Etap ${stageNumber}: Węzeł sceny ${loc.label ?? loc.node_id ?? ""}`.trim();
      case "scoped_testid":
        return `Etap ${stageNumber}: Kliknięcie ${loc.testid}`;
      case "aria_role":
        return `Etap ${stageNumber}: ${loc.name ? `${loc.role} "${loc.name}"` : loc.role}`;
      case "form_label":
        return `Etap ${stageNumber}: Pole ${loc.label}`;
      case "css_fallback":
        return `Etap ${stageNumber}: Kliknięcie ${loc.selector}`;
    }
  }
  return `Etap ${stageNumber}`;
}

function extractUrlPathname(rawUrl: string): string {
  try {
    if (rawUrl.startsWith("http://") || rawUrl.startsWith("https://")) {
      return new URL(rawUrl).pathname;
    }
  } catch {
    // Keep raw path fallback.
  }
  const qIdx = rawUrl.indexOf("?");
  return qIdx >= 0 ? rawUrl.slice(0, qIdx) : rawUrl;
}

/**
 * Infers deterministic OpenAPI v2 stage barriers (§3.4) from observed `/v2/*` HTTP/WS
 * mutations and the stage's `seal_action` without fixed sleep delays.
 */
export function inferStageBarriers(
  sealAction: UiActionSpec,
  activities: readonly ObservedRecorderHttpActivity[],
): StageBarrierSpec[] {
  const byKind = new Map<StageBarrierSpec["kind"], StageBarrierSpec>();
  const putBarrier = (barrier: StageBarrierSpec): void => {
    if (!byKind.has(barrier.kind)) {
      byKind.set(barrier.kind, barrier);
    }
  };

  for (const act of activities) {
    const method = act.method.toUpperCase();
    const pathname = extractUrlPathname(act.url);
    const status = act.status ?? 200;
    const isSuccess = status >= 200 && status < 300;
    if (!isSuccess) continue;

    const isMutating =
      method === "POST" || method === "PUT" || method === "PATCH" || method === "DELETE";

    // 1. Project lifecycle transitions
    if (
      (method === "POST" && pathname === "/v2/sessions") ||
      (method === "POST" && pathname === "/v2/sessions/current/persistence/imports")
    ) {
      putBarrier({ kind: "project_lifecycle_state" });
    } else if (method === "DELETE" && pathname.startsWith("/v2/sessions/")) {
      putBarrier({ kind: "project_lifecycle_state", expect_no_session: true });
    }

    // 2. Scene / ProblemIR mutations
    if (
      isMutating &&
      pathname.startsWith("/v2/sessions/current/model/") &&
      !pathname.endsWith("/analyze")
    ) {
      putBarrier({ kind: "scene_revision_advance", min_delta: 1 });
    }

    // 3. Simulation & meshing commands
    if (method === "POST" && pathname === "/v2/sessions/current/simulation/commands") {
      const reqRec = asRecord(act.requestBody);
      const cmdKind = typeof reqRec?.kind === "string" ? reqRec.kind.toLowerCase() : "";
      if (cmdKind === "mesh_build" || cmdKind === "fdm_grid_refresh") {
        putBarrier({ kind: "mesh_build_completed", timeout_ms: 60_000 });
      } else if (cmdKind === "close") {
        putBarrier({ kind: "project_lifecycle_state", expect_no_session: true });
      } else if (
        cmdKind === "run" ||
        cmdKind === "start" ||
        cmdKind === "relax" ||
        cmdKind === "solve" ||
        cmdKind === "resume" ||
        cmdKind === "compute_fields" ||
        cmdKind === "compute_energies"
      ) {
        putBarrier({
          kind: "simulation_run_completed",
          command_kind: cmdKind,
          timeout_ms: 180_000,
        });
      }
    }

    // 4. Binary field stream / field revision header
    const hasFieldHeader =
      act.responseHeaders &&
      Object.keys(act.responseHeaders).some(
        (k) => k.toLowerCase() === "x-fullmag-field-revision",
      );
    if (pathname.startsWith("/v2/sessions/current/data/fields/") || hasFieldHeader) {
      putBarrier({ kind: "field_revision_rendered" });
    }

    // 5. Workspace & visualization state settlements
    if (isMutating && pathname === "/v2/sessions/current/workspace/selection") {
      putBarrier({ kind: "workspace_state_settled", resource: "selection" });
    } else if (isMutating && pathname === "/v2/sessions/current/workspace/layout") {
      putBarrier({ kind: "workspace_state_settled", resource: "layout" });
    } else if (isMutating && pathname === "/v2/sessions/current/workspace/ribbon") {
      putBarrier({ kind: "workspace_state_settled", resource: "ribbon" });
    } else if (isMutating && pathname === "/v2/sessions/current/visualization/state") {
      putBarrier({ kind: "workspace_state_settled", resource: "visualization" });
    }
  }

  // Semantic action fallbacks when no live network observer was attached or before WS settles
  if (sealAction.kind === "inspector_apply") {
    putBarrier({ kind: "scene_revision_advance", min_delta: 1 });
  } else if (sealAction.kind === "viewport3d_pick") {
    putBarrier({ kind: "workspace_state_settled", resource: "selection" });
  } else if ("target" in sealAction && sealAction.target) {
    const loc = sealAction.target;
    if (loc.strategy === "scene_node") {
      putBarrier({ kind: "workspace_state_settled", resource: "selection" });
    } else if (loc.strategy === "action_id" || loc.strategy === "command_id") {
      const id = loc.strategy === "action_id" ? loc.action_id : loc.command_id;
      if (/^meshing\.(?:build|remesh|refresh)/i.test(id)) {
        putBarrier({ kind: "mesh_build_completed", timeout_ms: 60_000 });
        putBarrier({ kind: "field_revision_rendered" });
      } else if (/^simulation\.(?:run|start|relax|solve)\b/i.test(id)) {
        putBarrier({ kind: "simulation_run_completed", timeout_ms: 180_000 });
        putBarrier({ kind: "field_revision_rendered" });
      } else if (/^(?:start\.new|project\.new|project\.open)/i.test(id)) {
        putBarrier({ kind: "project_lifecycle_state" });
      } else if (/^project\.close/i.test(id)) {
        putBarrier({ kind: "project_lifecycle_state", expect_no_session: true });
      }
    } else if (loc.strategy === "aria_role" && loc.role === "menuitem" && loc.name) {
      if (/^(?:New Project|Open Project)/i.test(loc.name)) {
        putBarrier({ kind: "project_lifecycle_state" });
      } else if (/^Close Project/i.test(loc.name)) {
        putBarrier({ kind: "project_lifecycle_state", expect_no_session: true });
      }
    }
  }

  return [...byKind.values()];
}

export class FullmagRecorderSessionHost {
  private readonly apiClient: RecorderOpenApiV2Client;
  private readonly armOneShotTrustedPointerPassthroughFn: () => Promise<void>;
  private readonly dispatchTrustedClickFn: (
    x: number,
    y: number,
    modifiers: number,
  ) => Promise<void>;
  private readonly syncInjectedAgentConfigFn?: (config: {
    readonly sealModifier: SealModifier;
    readonly backgroundTracking: BackgroundTrackingMode;
  }) => Promise<void>;
  private readonly defaultGuardianCheckpoint: GuardianCheckpointKind;
  private readonly quietWindowMs: number;
  private readonly maxQuietWaitMs: number;
  private readonly onSnapshotChange?: (snapshot: RecorderSessionSnapshot) => void;
  private readonly onWireEvent?: (event: RecorderWireEvent) => void;

  private status: RecorderLifecycleStatus = "dirty_prep";
  private sealModifier: SealModifier;
  private backgroundTracking: BackgroundTrackingMode;
  private autoSeedCaptured = false;
  private uiSeed: UiSeedSpec | null = null;
  private autoSeedFmsCleanBase64: string | null = null;
  private readonly generatedFixtures = new Map<string, string>();
  private stages: UiStageSpec[] = [];
  private nextStageNumber = 1;
  private pendingSetupActions: UiActionSpec[] = [];
  private readonly latestGuardianReports = new Map<string, GuardianReport>();

  // Quiet-window HTTP mutation tracking during stage sealing
  private readonly observedSealHttpActivities: ObservedRecorderHttpActivity[] = [];
  private inFlightMutatingRequests = 0;
  private lastHttpActivityTimestampMs = 0;

  // ModelDriftGuard state (Spec §3.2.B)
  private driftBaselineSnapshot: DriftBaselineSnapshot | null = null;
  private ignoredExplorationActions: UiActionSpec[] = [];
  private unresolvedExplorationDrift = false;
  private driftAlert: ModelDriftAlertSnapshot | null = null;

  constructor(options: FullmagRecorderSessionHostOptions) {
    if (options.apiClient) {
      this.apiClient = options.apiClient;
    } else if (options.apiBaseUrl) {
      this.apiClient = createOpenApiV2RecorderClient({
        apiBaseUrl: options.apiBaseUrl,
        authToken: options.authToken,
        authoringPin: options.authoringPin,
        fetchImpl: options.fetchImpl,
      });
    } else {
      this.apiClient = {};
    }

    this.armOneShotTrustedPointerPassthroughFn = options.armOneShotTrustedPointerPassthrough;
    this.dispatchTrustedClickFn = options.dispatchTrustedClick;
    this.syncInjectedAgentConfigFn = options.syncInjectedAgentConfig;
    this.sealModifier = options.initialSealModifier === "alt" ? "alt" : "ctrl";
    this.backgroundTracking =
      options.initialBackgroundTracking === "ignore_explore" ? "ignore_explore" : "track";
    this.defaultGuardianCheckpoint = options.defaultGuardianCheckpoint ?? "quick";
    this.quietWindowMs = options.quietWindowMs ?? 0;
    this.maxQuietWaitMs = options.maxQuietWaitMs ?? 5_000;
    this.onSnapshotChange = options.onSnapshotChange;
    this.onWireEvent = options.onWireEvent;
  }

  getAutoSeed(): UiSeedSpec | null {
    return this.uiSeed;
  }

  getAutoSeedFmsBase64(): string | null {
    return this.autoSeedFmsCleanBase64;
  }

  getGeneratedFixtures(): Record<string, string> {
    const record: Record<string, string> = {};
    for (const [k, v] of this.generatedFixtures.entries()) {
      record[k] = v;
    }
    return record;
  }

  getStages(): readonly UiStageSpec[] {
    return [...this.stages];
  }

  getPendingSetupActions(): readonly UiActionSpec[] {
    return coalesceSetupActions(this.pendingSetupActions);
  }

  getSealModifier(): SealModifier {
    return this.sealModifier;
  }

  getBackgroundTracking(): BackgroundTrackingMode {
    return this.backgroundTracking;
  }

  hasUnresolvedExplorationDrift(): boolean {
    return this.unresolvedExplorationDrift;
  }

  getDriftAlert(): ModelDriftAlertSnapshot | null {
    return this.driftAlert;
  }

  recordGuardianReport(stageId: string, report: GuardianReport): void {
    this.latestGuardianReports.set(stageId, report);
    this.publishSnapshot();
  }

  getSnapshot(): RecorderSessionSnapshot {
    const reportsObj: Record<string, GuardianReport> = {};
    for (const [k, v] of this.latestGuardianReports.entries()) {
      reportsObj[k] = v;
    }
    return {
      protocolVersion: RECORDER_WIRE_PROTOCOL_VERSION,
      status: this.status,
      sealModifier: this.sealModifier,
      backgroundTracking: this.backgroundTracking,
      autoSeedCaptured: this.autoSeedCaptured,
      uiSeed: this.uiSeed,
      stages: [...this.stages],
      pendingSetupActions: this.getPendingSetupActions(),
      unresolvedExplorationDrift: this.unresolvedExplorationDrift,
      driftAlert: this.driftAlert,
      latestGuardianReports: reportsObj,
      generatedFixturePaths: [...this.generatedFixtures.keys()],
    };
  }

  private publishSnapshot(): RecorderSessionSnapshot {
    const snap = this.getSnapshot();
    this.onSnapshotChange?.(snap);
    this.onWireEvent?.({ type: "session_snapshot", snapshot: snap });
    return snap;
  }

  private assertNoUnresolvedExplorationDrift(): void {
    if (this.unresolvedExplorationDrift) {
      throw new Error(
        "UNRESOLVED_EXPLORATION_DRIFT: ModelDriftGuard detected a scene_revision mutation while in 'ignore_explore' mode. Call adoptDriftIntoSetupActions() or revertSessionDriftToSnapshot() before sealing a stage.",
      );
    }
  }

  async setSealModifier(next: SealModifier): Promise<void> {
    this.sealModifier = next === "alt" ? "alt" : "ctrl";
    await this.syncInjectedAgentConfigFn?.({
      sealModifier: this.sealModifier,
      backgroundTracking: this.backgroundTracking,
    });
    this.publishSnapshot();
  }

  async setBackgroundTracking(mode: BackgroundTrackingMode): Promise<void> {
    const normalized: BackgroundTrackingMode =
      mode === "ignore_explore" ? "ignore_explore" : "track";

    if (normalized === "ignore_explore") {
      let scene: Record<string, unknown> = { revision: 0 };
      let script = "";
      let checkpointId: string | null = null;

      if (this.apiClient.getModelScene) {
        scene = await this.apiClient.getModelScene();
      }
      if (this.apiClient.getModelScript) {
        script = await this.apiClient.getModelScript();
      }
      if (this.apiClient.createDriftCheckpoint) {
        checkpointId = await this.apiClient.createDriftCheckpoint().catch(() => null);
      }

      this.driftBaselineSnapshot = {
        scene,
        sceneRevision: extractSceneRevisionNumber(scene),
        script,
        checkpointId,
      };
      this.ignoredExplorationActions = [];
      this.unresolvedExplorationDrift = false;
      this.driftAlert = null;
    } else if (!this.unresolvedExplorationDrift) {
      this.ignoredExplorationActions = [];
      this.driftBaselineSnapshot = null;
    }

    this.backgroundTracking = normalized;
    await this.syncInjectedAgentConfigFn?.({
      sealModifier: this.sealModifier,
      backgroundTracking: this.backgroundTracking,
    });
    this.publishSnapshot();
  }

  async notifyObservedSceneRevision(observedRevision: number): Promise<void> {
    if (
      this.backgroundTracking !== "ignore_explore" ||
      !this.driftBaselineSnapshot ||
      !Number.isFinite(observedRevision)
    ) {
      return;
    }
    if (observedRevision > this.driftBaselineSnapshot.sceneRevision) {
      this.unresolvedExplorationDrift = true;
      const alert: ModelDriftAlertSnapshot = {
        baselineSceneRevision: this.driftBaselineSnapshot.sceneRevision,
        observedSceneRevision: observedRevision,
        hasActiveCheckpoint: this.driftBaselineSnapshot.checkpointId !== null,
        detectedAtIso: new Date().toISOString(),
      };
      this.driftAlert = alert;
      const snapshot = this.publishSnapshot();
      this.onWireEvent?.({
        type: "drift_detected",
        alert,
        snapshot,
      });
    }
  }

  async adoptDriftIntoSetupActions(): Promise<void> {
    const coalescedExploration = coalesceSetupActions(this.ignoredExplorationActions);
    if (coalescedExploration.length > 0) {
      this.pendingSetupActions = coalesceSetupActions([
        ...this.pendingSetupActions,
        ...coalescedExploration,
      ]);
    } else if (this.apiClient.getModelScript) {
      const currentScript = await this.apiClient.getModelScript();
      const prevScript = this.driftBaselineSnapshot?.script ?? "";
      if (currentScript && currentScript !== prevScript) {
        this.pendingSetupActions = coalesceSetupActions([
          ...this.pendingSetupActions,
          {
            kind: "codemirror_set",
            slot: "script-editor",
            text: currentScript,
          },
        ]);
      }
    }

    if (this.backgroundTracking === "ignore_explore") {
      const nextScene = this.apiClient.getModelScene
        ? await this.apiClient.getModelScene()
        : { revision: 0 };
      const nextScript = this.apiClient.getModelScript
        ? await this.apiClient.getModelScript()
        : "";
      const nextCp = this.apiClient.createDriftCheckpoint
        ? await this.apiClient.createDriftCheckpoint().catch(() => null)
        : null;
      this.driftBaselineSnapshot = {
        scene: nextScene,
        sceneRevision: extractSceneRevisionNumber(nextScene),
        script: nextScript,
        checkpointId: nextCp,
      };
    } else {
      this.driftBaselineSnapshot = null;
    }

    this.ignoredExplorationActions = [];
    this.unresolvedExplorationDrift = false;
    this.driftAlert = null;

    this.publishSnapshot();
  }

  async revertSessionDriftToSnapshot(): Promise<void> {
    const snapshot = this.driftBaselineSnapshot;
    if (!snapshot) {
      this.unresolvedExplorationDrift = false;
      this.driftAlert = null;
      this.ignoredExplorationActions = [];
      this.publishSnapshot();
      return;
    }

    if (this.apiClient.stopActiveRunIfAny) {
      await this.apiClient.stopActiveRunIfAny();
    }
    if (this.apiClient.restorePairedSceneAndScript) {
      await this.apiClient.restorePairedSceneAndScript(snapshot.scene, snapshot.script);
    }
    if (snapshot.checkpointId && this.apiClient.restoreDriftCheckpoint) {
      await this.apiClient.restoreDriftCheckpoint(snapshot.checkpointId);
    }

    if (this.backgroundTracking === "ignore_explore") {
      const nextScene = this.apiClient.getModelScene
        ? await this.apiClient.getModelScene()
        : snapshot.scene;
      const nextScript = this.apiClient.getModelScript
        ? await this.apiClient.getModelScript()
        : snapshot.script;
      const nextCp = this.apiClient.createDriftCheckpoint
        ? await this.apiClient.createDriftCheckpoint().catch(() => null)
        : snapshot.checkpointId;
      this.driftBaselineSnapshot = {
        scene: nextScene,
        sceneRevision: Math.max(
          snapshot.sceneRevision,
          extractSceneRevisionNumber(nextScene),
        ),
        script: nextScript,
        checkpointId: nextCp,
      };
    } else {
      this.driftBaselineSnapshot = null;
    }

    this.ignoredExplorationActions = [];
    this.unresolvedExplorationDrift = false;
    this.driftAlert = null;

    this.publishSnapshot();
  }

  recordBackgroundSetupAction(action: UiActionSpec): void {
    if (this.backgroundTracking === "ignore_explore") {
      this.ignoredExplorationActions.push(action);
      return;
    }
    this.pendingSetupActions = coalesceSetupActions([...this.pendingSetupActions, action]);
    this.publishSnapshot();
  }

  clearPendingSetupActions(): void {
    this.pendingSetupActions = [];
    this.publishSnapshot();
  }

  recordObservedHttpActivity(activity: ObservedRecorderHttpActivity): void {
    this.observedSealHttpActivities.push(activity);
    this.lastHttpActivityTimestampMs = Date.now();

    const pathname = extractUrlPathname(activity.url);
    const respRec = asRecord(activity.responseBody);
    const rev =
      typeof respRec?.scene_revision === "number"
        ? respRec.scene_revision
        : typeof respRec?.revision === "number" &&
            pathname.startsWith("/v2/sessions/current/model/")
          ? respRec.revision
          : null;
    if (rev !== null && this.backgroundTracking === "ignore_explore") {
      void this.notifyObservedSceneRevision(rev);
      return;
    }

    // Spec §3.2.B: stray solver / mesh command submission while in ignore_explore also triggers ModelDriftGuard
    const status = activity.status ?? 200;
    if (
      this.backgroundTracking === "ignore_explore" &&
      this.driftBaselineSnapshot !== null &&
      activity.method.toUpperCase() === "POST" &&
      pathname === "/v2/sessions/current/simulation/commands" &&
      status >= 200 &&
      status < 300
    ) {
      const reqRec = asRecord(activity.requestBody);
      const cmdKind = typeof reqRec?.kind === "string" ? reqRec.kind.toLowerCase() : "";
      if (cmdKind !== "stop") {
        this.unresolvedExplorationDrift = true;
        const alert: ModelDriftAlertSnapshot = {
          baselineSceneRevision: this.driftBaselineSnapshot.sceneRevision,
          observedSceneRevision: this.driftBaselineSnapshot.sceneRevision,
          hasActiveCheckpoint: this.driftBaselineSnapshot.checkpointId !== null,
          detectedAtIso: new Date().toISOString(),
        };
        this.driftAlert = alert;
        const snapshot = this.publishSnapshot();
        this.onWireEvent?.({
          type: "drift_detected",
          alert,
          snapshot,
        });
      }
    }
  }

  /**
   * Captures `Stage 0 (Auto-Seed)` atomically BEFORE executing `Stage 1`'s seal click
   * (Spec §3.2.A, Review Focus #1, Ruling P3-R5):
   * 1) Active session with present/completed mesh build OR simulation run -> `fms_archive` (`restore_mode: "resume"`)
   * 2) Active session with model script only -> `python_script` (`fixtures/auto_seed.py`)
   * 3) No active session (`null` / 404) -> `empty_workspace`
   */
  async captureStage0AutoSeed(extraContext?: {
    readonly localStorage?: Readonly<Record<string, string>>;
    readonly camera?: Viewport3DCameraSnapshot | null;
  }): Promise<UiSeedSpec> {
    if (this.autoSeedCaptured && this.uiSeed) {
      return this.uiSeed;
    }

    const activeSession = this.apiClient.getCurrentSession
      ? await this.apiClient.getCurrentSession()
      : null;

    const rawBundle: RecorderWorkspaceStateBundle = this.apiClient.getWorkspaceBundle
      ? await this.apiClient.getWorkspaceBundle()
      : {};
    const mergedWorkspaceBundle: RecorderWorkspaceStateBundle = {
      ...rawBundle,
      ...(extraContext?.camera && !rawBundle.camera ? { camera: extraContext.camera } : {}),
      ...(extraContext?.localStorage &&
      Object.keys(extraContext.localStorage).length > 0 &&
      !rawBundle.localStorage
        ? { localStorage: extraContext.localStorage }
        : {}),
    };
    const workspaceStatePath = "fixtures/auto_seed.workspace.json";
    this.generatedFixtures.set(
      workspaceStatePath,
      `${JSON.stringify(mergedWorkspaceBundle, null, 2)}\n`,
    );

    if (!activeSession) {
      this.uiSeed = {
        kind: "empty_workspace",
        workspace_state_path: workspaceStatePath,
      };
      this.autoSeedCaptured = true;
      this.status = "recording";
      this.publishSnapshot();
      return this.uiSeed;
    }

    const [latestMesh, currentRun] = await Promise.all([
      this.apiClient.getLatestSuccessfulMeshBuild
        ? this.apiClient.getLatestSuccessfulMeshBuild()
        : Promise.resolve(null),
      this.apiClient.getCurrentRun
        ? this.apiClient.getCurrentRun()
        : Promise.resolve(null),
    ]);

    if (
      hasCompletedOrPresentMeshBuild(latestMesh) ||
      hasCompletedOrPresentSimulationRun(currentRun)
    ) {
      if (!this.apiClient.exportSessionFmsBase64) {
        throw new Error(
          "AUTO_SEED_EXPORT_UNAVAILABLE: session has pre-built mesh or simulation results, but apiClient.exportSessionFmsBase64 is not configured.",
        );
      }
      const rawBase64 = await this.apiClient.exportSessionFmsBase64();
      const encoded = encodeFmsFixtureWithBase64Prefix(rawBase64);
      const archivePath = "fixtures/auto_seed.fms";
      this.autoSeedFmsCleanBase64 = encoded.cleanBase64;
      this.generatedFixtures.set(archivePath, encoded.fixtureContent);
      this.uiSeed = {
        kind: "fms_archive",
        archive_path: archivePath,
        restore_mode: "resume",
        workspace_state_path: workspaceStatePath,
      };
    } else {
      const scriptSource = this.apiClient.getModelScript
        ? await this.apiClient.getModelScript()
        : "";
      const scriptPath = "fixtures/auto_seed.py";
      this.generatedFixtures.set(scriptPath, scriptSource);
      this.uiSeed = {
        kind: "python_script",
        script_path: scriptPath,
        workspace_state_path: workspaceStatePath,
      };
    }

    this.autoSeedCaptured = true;
    this.status = "recording";
    this.publishSnapshot();
    return this.uiSeed;
  }

  private async waitForSealQuietWindow(): Promise<void> {
    if (this.quietWindowMs <= 0 && this.inFlightMutatingRequests <= 0) {
      await Promise.resolve();
      return;
    }
    const startMs = Date.now();
    this.lastHttpActivityTimestampMs = startMs;
    const quietMs = Math.max(10, this.quietWindowMs);

    while (Date.now() - startMs < this.maxQuietWaitMs) {
      const idleElapsed = Date.now() - this.lastHttpActivityTimestampMs;
      if (this.inFlightMutatingRequests <= 0 && idleElapsed >= quietMs) {
        return;
      }
      await new Promise<void>((resolve) => {
        setTimeout(resolve, Math.min(25, quietMs));
      });
    }
  }

  private allocateNextStageId(): { readonly stageId: string; readonly stageNumber: number } {
    for (const existing of this.stages) {
      const m = /^stage_(\d+)$/.exec(existing.stage_id);
      if (m) {
        const num = Number(m[1]);
        if (num >= this.nextStageNumber) {
          this.nextStageNumber = num + 1;
        }
      }
    }
    const stageNumber = this.nextStageNumber;
    this.nextStageNumber += 1;
    return { stageId: `stage_${stageNumber}`, stageNumber };
  }

  private async resolvePostPickSelectedObjectNames(): Promise<readonly string[] | undefined> {
    if (!this.apiClient.getWorkspaceBundle) {
      return undefined;
    }
    try {
      const bundle = await this.apiClient.getWorkspaceBundle();
      const sel = asRecord(bundle.selection);
      if (!sel) return undefined;

      const names: string[] = [];
      if (Array.isArray(sel.selected_object_names)) {
        for (const item of sel.selected_object_names) {
          if (typeof item === "string" && item.trim().length > 0) {
            names.push(item.trim());
          }
        }
      }
      if (names.length > 0) {
        return names;
      }

      const rawIds: string[] = [];
      if (typeof sel.selected_object_id === "string" && sel.selected_object_id.trim().length > 0) {
        rawIds.push(sel.selected_object_id.trim());
      } else if (Array.isArray(sel.object_ids)) {
        for (const id of sel.object_ids) {
          if (typeof id === "string" && id.trim().length > 0) {
            rawIds.push(id.trim());
          }
        }
      }
      if (rawIds.length === 0) {
        return undefined;
      }

      const scene = this.apiClient.getModelScene
        ? await this.apiClient.getModelScene().catch(() => null)
        : null;
      const objects = Array.isArray(scene?.objects) ? scene.objects : [];
      for (const id of rawIds) {
        let resolvedName = id;
        for (const rawObj of objects) {
          const rec = asRecord(rawObj);
          if (rec && (rec.id === id || rec.object_id === id)) {
            if (typeof rec.name === "string" && rec.name.trim().length > 0) {
              resolvedName = rec.name.trim();
            }
            break;
          }
        }
        if (!names.includes(resolvedName)) {
          names.push(resolvedName);
        }
      }
      return names.length > 0 ? names : undefined;
    } catch {
      return undefined;
    }
  }

  /**
   * Handles a captured `Ctrl+Click` / `Cmd+Click` (or `Alt+Click`) seal event from `injectedAgent`:
   * 1) On first seal, captures `Stage 0 (Auto-Seed)` BEFORE executing the click, and folds any
   *    uncommitted dirty staged Inspector inputs into `Stage 1.setup_actions[]`.
   * 2) Arms `armOneShotTrustedPointerPassthrough()` BEFORE invoking `dispatchTrustedClick(x, y, 0)`.
   * 3) Observes `/v2/*` mutations, infers deterministic barriers, and records `UiStageSpec`.
   */
  async handleCapturedSealPointerDown(
    payload: CapturedSealPointerDownPayload,
  ): Promise<UiStageSpec> {
    this.assertNoUnresolvedExplorationDrift();

    if (!this.autoSeedCaptured) {
      await this.captureStage0AutoSeed({
        localStorage: payload.localStorageSnapshot,
        camera: payload.cameraSnapshot,
      });
    }

    const setupActions = coalesceSetupActions([
      ...this.pendingSetupActions,
      ...(payload.inspectorDirtyDraftActions ?? []),
    ]);
    this.pendingSetupActions = [];
    this.observedSealHttpActivities.length = 0;

    // Review Focus #1: Arm one-shot passthrough BEFORE dispatching trusted browser click (modifiers=0)
    await this.armOneShotTrustedPointerPassthroughFn();
    await this.dispatchTrustedClickFn(payload.clientX, payload.clientY, 0);

    await this.waitForSealQuietWindow();

    let sealAction: UiActionSpec;
    if (payload.sealActionKindHint === "viewport3d_pick" && payload.viewportPick) {
      const expectedSelectedNames = await this.resolvePostPickSelectedObjectNames();
      sealAction = {
        kind: "viewport3d_pick",
        target: payload.target,
        uv: [payload.viewportPick.uv[0], payload.viewportPick.uv[1]],
        ...(payload.viewportPick.camera_pose
          ? { camera_pose: payload.viewportPick.camera_pose }
          : {}),
        ...(expectedSelectedNames ? { expected_selected_names: expectedSelectedNames } : {}),
      };
    } else if (isInspectorApplySealTarget(payload)) {
      sealAction = {
        kind: "inspector_apply",
        target: payload.target,
        assert_dom_root_preserved: true,
      };
    } else if (payload.sealActionKindHint === "toggle_switch") {
      sealAction = {
        kind: "toggle_switch",
        target: payload.target,
        ...(typeof payload.expectedChecked === "boolean"
          ? { expected_checked: payload.expectedChecked }
          : {}),
      };
    } else {
      sealAction = {
        kind: "click",
        target: payload.target,
      };
    }

    const barriers = inferStageBarriers(sealAction, this.observedSealHttpActivities);
    this.observedSealHttpActivities.length = 0;

    const { stageId, stageNumber } = this.allocateNextStageId();
    const stage: UiStageSpec = {
      stage_id: stageId,
      title: buildDefaultStageTitle(stageNumber, sealAction, payload.suggestedTitle),
      setup_actions: setupActions,
      seal_action: sealAction,
      barriers,
      assertions: [],
      guardian_checkpoint: this.defaultGuardianCheckpoint,
    };

    this.stages.push(stage);
    const snapshot = this.publishSnapshot();
    this.onWireEvent?.({ type: "stage_sealed", stage, snapshot });
    return stage;
  }

  /**
   * Seals the current pending setup actions immediately without a click (`[+ Zamknij etap teraz]`),
   * emitting `seal_action: { kind: "noop_seal" }`.
   */
  async sealCurrentPendingStageNow(
    title?: string,
    options?: {
      readonly barriers?: readonly StageBarrierSpec[];
      readonly guardianCheckpoint?: GuardianCheckpointKind;
    },
  ): Promise<UiStageSpec> {
    this.assertNoUnresolvedExplorationDrift();

    if (!this.autoSeedCaptured) {
      await this.captureStage0AutoSeed();
    }

    const setupActions = coalesceSetupActions(this.pendingSetupActions);
    this.pendingSetupActions = [];

    const sealAction: UiActionSpec = {
      kind: "noop_seal",
      reason: "manual_rail_seal",
    };
    const barriers =
      options?.barriers !== undefined
        ? [...options.barriers]
        : inferStageBarriers(sealAction, this.observedSealHttpActivities);
    this.observedSealHttpActivities.length = 0;

    const { stageId, stageNumber } = this.allocateNextStageId();
    const stage: UiStageSpec = {
      stage_id: stageId,
      title: buildDefaultStageTitle(stageNumber, sealAction, title),
      setup_actions: setupActions,
      seal_action: sealAction,
      barriers,
      assertions: [],
      guardian_checkpoint: options?.guardianCheckpoint ?? this.defaultGuardianCheckpoint,
    };

    this.stages.push(stage);
    const snapshot = this.publishSnapshot();
    this.onWireEvent?.({ type: "stage_sealed", stage, snapshot });
    return stage;
  }

  renameStage(stageId: string, nextTitle: string): UiStageSpec {
    const trimmed = nextTitle.trim();
    if (!trimmed) {
      throw new Error("STAGE_TITLE_EMPTY: stage title must be non-empty.");
    }
    const index = this.stages.findIndex((s) => s.stage_id === stageId);
    if (index < 0) {
      throw new Error(`STAGE_NOT_FOUND: unknown stage_id '${stageId}'.`);
    }
    const updated: UiStageSpec = {
      ...this.stages[index]!,
      title: trimmed,
    };
    this.stages[index] = updated;
    this.publishSnapshot();
    return updated;
  }

  deleteStage(stageId: string): void {
    const index = this.stages.findIndex((s) => s.stage_id === stageId);
    if (index < 0) {
      throw new Error(`STAGE_NOT_FOUND: unknown stage_id '${stageId}'.`);
    }
    this.stages.splice(index, 1);
    this.latestGuardianReports.delete(stageId);
    this.publishSnapshot();
  }

  reorderStages(orderedStageIds: readonly string[]): readonly UiStageSpec[] {
    if (orderedStageIds.length !== this.stages.length) {
      throw new Error(
        `STAGE_REORDER_MISMATCH: expected ${this.stages.length} stage IDs, received ${orderedStageIds.length}.`,
      );
    }
    const byId = new Map(this.stages.map((s) => [s.stage_id, s] as const));
    const reordered: UiStageSpec[] = [];
    const seen = new Set<string>();
    for (const id of orderedStageIds) {
      if (seen.has(id)) {
        throw new Error(`STAGE_REORDER_DUPLICATE: duplicate stage_id '${id}'.`);
      }
      const stage = byId.get(id);
      if (!stage) {
        throw new Error(`STAGE_NOT_FOUND: unknown stage_id '${id}'.`);
      }
      seen.add(id);
      reordered.push(stage);
    }
    this.stages = reordered;
    this.publishSnapshot();
    return this.getStages();
  }

  async handleWireEvent(event: RecorderWireEvent): Promise<void> {
    switch (event.type) {
      case "captured_seal_pointerdown":
        await this.handleCapturedSealPointerDown(event.payload);
        return;
      case "background_setup_action":
        // During Phase 0 ("na brudno", before Stage 0 Auto-Seed), free exploration clicks/inputs
        // do not enter setup_actions (dirty Inspector drafts are carried on first seal payload).
        if (!this.autoSeedCaptured) {
          return;
        }
        this.recordBackgroundSetupAction(event.action);
        return;
      case "toggle_seal_modifier_shortcut":
        await this.setSealModifier(event.nextSealModifier);
        return;
      case "observed_scene_revision":
        await this.notifyObservedSceneRevision(event.revision);
        return;
      case "observed_http_activity":
        this.recordObservedHttpActivity(event.activity);
        return;
      default:
        return;
    }
  }

  async handleWireCommand(command: RecorderWireCommand): Promise<RecorderSessionSnapshot> {
    switch (command.type) {
      case "set_seal_modifier":
        await this.setSealModifier(command.sealModifier);
        return this.getSnapshot();
      case "set_background_tracking":
        await this.setBackgroundTracking(command.mode);
        return this.getSnapshot();
      case "seal_pending_stage_now":
        await this.sealCurrentPendingStageNow(command.title, {
          barriers: command.barriers,
          guardianCheckpoint: command.guardianCheckpoint,
        });
        return this.getSnapshot();
      case "rename_stage":
        this.renameStage(command.stageId, command.title);
        return this.getSnapshot();
      case "delete_stage":
        this.deleteStage(command.stageId);
        return this.getSnapshot();
      case "reorder_stages":
        this.reorderStages(command.orderedStageIds);
        return this.getSnapshot();
      case "clear_pending_setup_actions":
        this.clearPendingSetupActions();
        return this.getSnapshot();
      case "adopt_exploration_drift":
        await this.adoptDriftIntoSetupActions();
        return this.getSnapshot();
      case "revert_exploration_drift":
        await this.revertSessionDriftToSnapshot();
        return this.getSnapshot();
      case "request_snapshot":
        return this.publishSnapshot();
    }
  }

  /**
   * Attaches Playwright `Page` / Mode A `Frame` network & binding hooks to a `FullmagRecorderSessionHost`
   * instance for live Mode A and Mode B recording sessions.
   */
  async attachPlaywrightTarget(
    page: Page,
    target: Page | Frame = page,
  ): Promise<{ detach: () => void }> {
    const targetIsFrame = isFrameTarget(target);
    const detachBinding = await registerPageRecorderEmitSubscriber(
      page,
      (source, rawEvent) => {
        if (targetIsFrame) {
          if (source?.frame && source.frame !== target) {
            return;
          }
        } else if (
          source?.frame &&
          typeof (page as unknown as { mainFrame?: () => Frame }).mainFrame === "function" &&
          source.frame !== page.mainFrame()
        ) {
          return;
        }
        if (
          rawEvent &&
          typeof rawEvent === "object" &&
          typeof (rawEvent as { type?: unknown }).type === "string"
        ) {
          void this.handleWireEvent(rawEvent as RecorderWireEvent);
        }
      },
    );

    const script = buildInjectedRecorderAgentScript({
      sealModifier: this.sealModifier,
      backgroundTracking: this.backgroundTracking,
    });
    await page.addInitScript(script).catch(() => {});
    await target.evaluate(script).catch(() => {});

    const activeMutatingReqs = new Set<unknown>();
    const onRequest = (req: { method(): string; url(): string }): void => {
      const m = req.method().toUpperCase();
      const u = req.url();
      if (
        (m === "POST" || m === "PUT" || m === "PATCH" || m === "DELETE") &&
        u.includes("/v2/") &&
        !u.includes("/client-acks")
      ) {
        activeMutatingReqs.add(req);
        this.inFlightMutatingRequests = activeMutatingReqs.size;
        this.lastHttpActivityTimestampMs = Date.now();
      }
    };
    const onRequestDone = (req: unknown): void => {
      if (activeMutatingReqs.delete(req)) {
        this.inFlightMutatingRequests = activeMutatingReqs.size;
        this.lastHttpActivityTimestampMs = Date.now();
      }
    };
    const onResponse = (res: {
      url(): string;
      status(): number;
      headers(): Record<string, string>;
      request(): { method(): string; postData(): string | null };
      json(): Promise<unknown>;
    }): void => {
      const url = res.url();
      if (!url.includes("/v2/")) return;
      const method = res.request().method().toUpperCase();
      let reqBody: unknown = undefined;
      try {
        const rawPost = res.request().postData();
        if (rawPost) reqBody = JSON.parse(rawPost);
      } catch {
        // Non-JSON post body
      }
      void res
        .json()
        .catch(() => undefined)
        .then((respBody) => {
          this.recordObservedHttpActivity({
            method,
            url,
            status: res.status(),
            requestBody: reqBody,
            responseBody: respBody,
            responseHeaders: res.headers(),
          });
        });
    };

    page.on("request", onRequest as any);
    page.on("requestfinished", onRequestDone as any);
    page.on("requestfailed", onRequestDone as any);
    page.on("response", onResponse as any);

    return {
      detach: () => {
        detachBinding();
        page.off("request", onRequest as any);
        page.off("requestfinished", onRequestDone as any);
        page.off("requestfailed", onRequestDone as any);
        page.off("response", onResponse as any);
        activeMutatingReqs.clear();
        this.inFlightMutatingRequests = 0;
      },
    };
  }
}

type RecorderPageBindingSubscriber = (
  source: { readonly frame?: Frame; readonly page?: Page },
  rawEvent: unknown,
) => void;

const PAGE_RECORDER_BINDING_SUBSCRIBERS = new WeakMap<
  object,
  Set<RecorderPageBindingSubscriber>
>();

async function registerPageRecorderEmitSubscriber(
  page: Page,
  subscriber: RecorderPageBindingSubscriber,
): Promise<() => void> {
  const pageKey = page as unknown as object;
  let subscribers = PAGE_RECORDER_BINDING_SUBSCRIBERS.get(pageKey);
  if (!subscribers) {
    subscribers = new Set<RecorderPageBindingSubscriber>();
    PAGE_RECORDER_BINDING_SUBSCRIBERS.set(pageKey, subscribers);
    const maybeExpose = (
      page as unknown as {
        exposeBinding?: (
          name: string,
          callback: (
            source: { readonly frame?: Frame; readonly page?: Page },
            rawEvent: unknown,
          ) => void,
        ) => Promise<void>;
      }
    ).exposeBinding;
    if (typeof maybeExpose === "function") {
      const boundSet = subscribers;
      await maybeExpose
        .call(page, "__fmvRecorderEmit", (source, rawEvent) => {
          for (const sub of [...boundSet]) {
            sub(source, rawEvent);
          }
        })
        .catch((err: unknown) => {
          const msg = err instanceof Error ? err.message : String(err);
          if (!msg.includes("already registered")) {
            throw err;
          }
        });
    }
  }
  subscribers.add(subscriber);
  return () => {
    subscribers?.delete(subscriber);
  };
}

/**
 * Helper building Playwright-backed `armOneShotTrustedPointerPassthrough` and
 * `dispatchTrustedClick` callbacks (automatically offsetting Mode A `<iframe>` coordinates).
 */
export function createPlaywrightTrustedClickBridge(
  page: Page,
  target: Page | Frame = page,
): {
  readonly armOneShotTrustedPointerPassthrough: () => Promise<void>;
  readonly dispatchTrustedClick: (
    clientX: number,
    clientY: number,
    modifiers: number,
  ) => Promise<void>;
  readonly syncInjectedAgentConfig: (config: {
    readonly sealModifier: SealModifier;
    readonly backgroundTracking: BackgroundTrackingMode;
  }) => Promise<void>;
} {
  return {
    armOneShotTrustedPointerPassthrough: async () => {
      await target.evaluate(() => {
        (
          globalThis as unknown as {
            __FMV_PASSTHROUGH_NEXT_TRUSTED_POINTER__?: boolean;
          }
        ).__FMV_PASSTHROUGH_NEXT_TRUSTED_POINTER__ = true;
      });
    },
    dispatchTrustedClick: async (clientX, clientY, _modifiers) => {
      let pageX = clientX;
      let pageY = clientY;
      if (isFrameTarget(target)) {
        const frameHandle = await target.frameElement();
        const iframeRect = await frameHandle.boundingBox();
        const offset = resolveTargetScreenshotClip(
          {
            x: clientX,
            y: clientY,
            width: 1,
            height: 1,
          },
          iframeRect,
        );
        pageX = offset.x;
        pageY = offset.y;
      }
      await page.mouse.click(pageX, pageY);
    },
    syncInjectedAgentConfig: async (config) => {
      await target.evaluate((cfg) => {
        const agent = (
          globalThis as unknown as {
            __FMV_RECORDER_AGENT__?: {
              setSealModifier(m: SealModifier): void;
              setBackgroundTracking(b: BackgroundTrackingMode): void;
            };
          }
        ).__FMV_RECORDER_AGENT__;
        agent?.setSealModifier(cfg.sealModifier);
        agent?.setBackgroundTracking(cfg.backgroundTracking);
      }, config);
    },
  };
}
