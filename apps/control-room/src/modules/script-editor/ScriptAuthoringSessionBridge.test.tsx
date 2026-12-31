// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";

import {
  ControlRoomApi,
  ModelMutationCancelledError,
} from "@/kernel/api/ControlRoomApi";
import {
  MODEL_MATERIAL_PATH,
  MODEL_OBJECT_GEOMETRY_PATH,
  MODEL_SCENE_PATH,
  MODEL_SCRIPT_ANALYZE_PATH,
  MODEL_SCRIPT_APPLY_PATH,
  MODEL_SCRIPT_BIND_PATH,
  MODEL_SCRIPT_PATCH_PATH,
  MODEL_SCRIPT_PATH,
  MODEL_SCRIPT_RESTORE_PATH,
  MODEL_SCRIPT_SAVE_PATH,
  MODEL_STUDY_PATH,
  MODEL_SYNCS_PATH,
  MODEL_TRANSACTIONS_PATH,
  PLATFORM_DSL_SCHEMA_PATH,
  SCRIPT_AUTHORING_PIN_HEADER,
  SESSIONS_PATH,
  SESSION_STATUS_PATH,
  SIMULATION_COMMANDS_PATH,
} from "@/kernel/api/apiPaths";
import { AuthoringHistoryController } from "@/kernel/authoring/AuthoringHistoryController";
import { runAuthoringMutationWithHistory } from "@/kernel/authoring/authoringHistoryMutation";
import { PendingFormRegistry } from "@/kernel/authoring/PendingFormRegistry";
import { studyComputeDraftBlockedReason } from "@/kernel/authoring/studyComputeDraftGuard";
import { EventBus } from "@/kernel/events/EventBus";
import type { KernelEventMap } from "@/kernel/events/eventTypes";
import { KernelContext } from "@/kernel/KernelContext";
import { LayoutController } from "@/kernel/layout/LayoutController";
import { ResourceInvalidationController } from "@/kernel/resources/ResourceInvalidationController";
import { SelectionController } from "@/kernel/selection/SelectionController";
import type { KernelApi } from "@/kernel/types";

import { ScriptAuthoringSessionBridge } from "./ScriptAuthoringSessionBridge";
import {
  computeUtf8Sha256Hex,
  deriveProposedTargetPaths,
  resolveRunLockStatus,
} from "./scriptAuthoringBridgeHelpers";
import {
  getScriptEditorHostActions,
  invokeScriptApplyToScene,
  invokeScriptKeepBuffer,
  invokeScriptReloadFromDisk,
  invokeScriptSaveToDisk,
  invokeScriptSyncUnpatched,
} from "./scriptEditorHostActions";
import {
  resolveSyncedAppliedScriptSource,
  scriptEditorStore,
} from "./scriptEditorStore";

(globalThis as unknown as { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const BASE_HEADERS = {
  "content-type": "application/json",
  "x-api-contract-version": "1.0.0",
};

function jsonResponse(body: unknown, status = 200, extra: Record<string, string> = {}): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { ...BASE_HEADERS, ...extra },
  });
}

function minimalAnalysis(source: string, cursorByte = 0) {
  return {
    surface: "study_builder" as const,
    style: {
      line_ending: "lf" as const,
      quote_style: "double" as const,
      indent_width: 4,
      uses_tabs: false,
      trailing_comma: false,
      fm_alias: "fm",
      study_var: "study",
      has_bom: false,
    },
    cells: [],
    constants: [],
    commands: [],
    diagnostics: [],
    bindings: [],
    cursor_context: {
      kind: "document" as const,
      cursor_byte: cursorByte,
      position: { line: 1, column: 1 },
      span: { start: 0, end: source.length },
    },
    has_syntax_errors: false,
    line_count: source.split("\n").length,
  };
}

const activeMounts: Array<{ root: Root; host: HTMLDivElement }> = [];

afterEach(() => {
  vi.useRealTimers();
  delete window.__TAURI__;
  for (const item of activeMounts.splice(0)) {
    act(() => {
      item.root.unmount();
    });
    item.host.remove();
  }
  scriptEditorStore.resetForSessionChange(null, { resetPreferences: true });
});

async function waitForCondition(
  predicate: () => boolean,
  label = "condition",
  maxAttempts = 40,
): Promise<void> {
  for (let i = 0; i < maxAttempts; i += 1) {
    if (predicate()) return;
    await act(async () => {
      await new Promise<void>((resolve) => {
        setTimeout(resolve, 5);
      });
    });
  }
  if (!predicate()) {
    throw new Error(`Timed out waiting for ${label}`);
  }
}

function createBridgeHarness(options?: {
  readonly initialSource?: string;
  readonly origin?: "user_file" | "generated" | "project" | "none";
  readonly diskWritePolicy?:
    | "direct"
    | "explicit_save_only"
    | "export_copy_only"
    | "host_dialog_required";
  readonly initialDiskDrift?: boolean;
  readonly initialDiskSource?: string | null;
  readonly patchCommitMode?: "commit" | "unpatchable" | "uncommitted";
  readonly restoreHistoryExpired?: boolean;
  readonly rebaseSafe?: boolean;
  readonly saveDiskConflict?: { readonly actualSha: string; readonly diskSource: string } | null;
  readonly managedCopySaveFlags?: {
    readonly savedPath: string;
    readonly unsavedToDisk: boolean;
    readonly diskDrift: boolean;
  } | null;
  readonly deletePreviewRefs?: number;
  readonly solverState?: string;
  readonly lifecycleSolverState?: string;
  readonly failCommandSubmit?: string | null;
  readonly deferApply?: boolean;
  readonly deferPatch?: boolean;
  readonly apiOptions?: {
    readonly allowLocalAuthoringPin?: boolean;
    readonly authToken?: string | null;
    readonly baseUrl?: string;
    readonly expectedApiInstance?: string | null;
  };
}) {
  const initialSource = options?.initialSource ?? "import fullmag as fm\nm.Ms = 800e3\n";
  let currentOrigin = options?.origin ?? "user_file";
  let currentScriptPath = "/state/sessions/sess-live/sim.py";
  let currentScriptSource = initialSource;
  let currentScriptRev = 1;
  let currentSceneRev = 1;
  let currentBindingId = "bind-live-1";
  let currentBindingRev = 1;
  let currentDiskWritePolicy = options?.diskWritePolicy ?? "explicit_save_only";
  let currentDiskSha: string | null = null;
  let currentDiskSource: string | null = options?.initialDiskSource ?? null;
  let currentManagedCopyPath: string | null = null;
  let currentUnsavedToDisk = false;
  let currentDiskDrift = options?.initialDiskDrift ?? false;
  let releaseDeferredApply: (() => void) | null = null;
  let releaseDeferredPatch: (() => void) | null = null;
  const calls: Array<{ method: string; path: string; body?: unknown; headers: Headers }> = [];

  const fetchMock = vi.fn<typeof fetch>(async (input, init) => {
    const url = new URL(typeof input === "string" ? input : input instanceof URL ? input.href : input.url);
    const method = (init?.method ?? "GET").toUpperCase();
    const rawBodyText =
      typeof init?.body === "string"
        ? init.body
        : init?.body instanceof ArrayBuffer || ArrayBuffer.isView(init?.body)
          ? new TextDecoder().decode(init.body)
          : undefined;
    const rawBody = rawBodyText ? JSON.parse(rawBodyText) : undefined;
    calls.push({ method, path: url.pathname, body: rawBody, headers: new Headers(init?.headers) });

    if (url.pathname === SESSIONS_PATH && method === "GET") {
      return jsonResponse({
        sessions: [
          {
            session_id: "sess-live",
            session_epoch: "epoch-1",
            current: true,
            created_at: "2026-12-02T00:00:00Z",
          },
        ],
      });
    }

    if (url.pathname === SESSION_STATUS_PATH && method === "GET") {
      return jsonResponse({
        api_contract_version: "1.0.0",
        session: {
          session_id: "sess-live",
          session_epoch: "epoch-1",
          request_scope_epoch: "req-1",
          created_at: "2026-12-02T00:00:00Z",
        },
        solver: { state: options?.solverState ?? "idle" },
        lifecycle: {
          solver: options?.lifecycleSolverState ?? options?.solverState ?? "idle",
          session_resource: "active",
          connectivity: "connected",
          commandability: "allowed",
        },
        run: null,
        resources: {
          scene_revision: currentSceneRev,
          script_revision: currentScriptRev,
        },
      });
    }

    if (url.pathname === PLATFORM_DSL_SCHEMA_PATH) {
      return jsonResponse(
        {
          schema_version: "dsl_schema.v1",
          schema_sha256: "schema-sha-1",
          commands: {
            "study.add_magnet": {
              id: "study.add_magnet",
              name: "add_magnet",
              domain: "geometry_materials",
              summary: "Add magnet",
              params: [],
            },
          },
          attributes: {},
          enums: {},
          param_groups: {},
          quantities: [],
        },
        200,
        { etag: '"dsl-etag-1"' },
      );
    }

    if (url.pathname === MODEL_SCRIPT_PATH && method === "GET") {
      const sha = await computeUtf8Sha256Hex(currentScriptSource);
      return jsonResponse({
        script_path: currentScriptPath,
        source: currentScriptSource,
        bytes: currentScriptSource.length,
        origin: currentOrigin,
        managed_copy_path: currentManagedCopyPath,
        canonical: currentOrigin !== "user_file",
        script_revision: currentScriptRev,
        scene_revision: currentSceneRev,
        script_binding_id: currentBindingId,
        binding_revision: currentBindingRev,
        source_sha256: sha,
        disk_sha256: currentDiskSha ?? sha,
        disk_source: currentDiskDrift ? currentDiskSource : null,
        disk_write_policy: currentDiskWritePolicy,
        unsaved_to_disk: currentUnsavedToDisk,
        disk_drift: currentDiskDrift,
        unpatched_scene_drift: false,
        bindings: [],
      });
    }

    if (url.pathname === MODEL_SCENE_PATH && method === "GET") {
      return jsonResponse({
        revision: currentSceneRev,
        scene_revision: currentSceneRev,
        objects: [{ id: "mag_1", name: "Free Layer" }],
      });
    }

    if (url.pathname === MODEL_SYNCS_PATH && method === "POST") {
      currentScriptSource =
        'import fullmag as fm\nstudy = fm.study("synced")\nstudy.engine("fdm")\nstudy.device("auto", precision="double")\n';
      currentScriptRev += 1;
      return jsonResponse({
        script_path: currentScriptPath,
        written: true,
        bytes_written: currentScriptSource.length,
        written_to: "script",
        source_script_modified: true,
        source: currentScriptSource,
        scene_revision: currentSceneRev,
        fidelity: "not_checked",
      });
    }

    if (url.pathname === MODEL_SCRIPT_ANALYZE_PATH) {
      const src = String(rawBody?.source ?? "");
      const cursor = Number(rawBody?.cursor_byte ?? 0);
      return jsonResponse({
        analysis: minimalAnalysis(src, cursor),
        script_revision: currentScriptRev,
        scene_revision: currentSceneRev,
        source_sha256: await computeUtf8Sha256Hex(src),
        matches_applied: src === currentScriptSource,
      });
    }

    if (url.pathname === MODEL_SCRIPT_PATCH_PATH) {
      if (rawBody?.delete_entity_preview) {
        const refCount = options?.deletePreviewRefs ?? 0;
        return jsonResponse({
          result: {
            applied_ops: 0,
            edits: [],
            rebase_safe: true,
            delete_preview: {
              entity_id: rawBody.delete_entity_preview.entity_id,
              handle_var: "m",
              impacted_surfaces: refCount > 0 ? ["couplings"] : [],
              owned_statement_spans: [],
              references: Array.from({ length: refCount }, (_, i) => ({
                surface: "couplings",
                callee_or_context: "study.add_coupling",
                matched_token: "m",
                snippet: `study.add_coupling(m, other_${i})`,
                span: { start: 0, end: 20 },
                start: { line: 4 + i, column: 1 },
                end: { line: 4 + i, column: 20 },
                blocks_auto_delete: false,
                auto_removable: true,
              })),
              safe_to_delete_without_cascade: refCount === 0,
              can_cascade_delete_cleanly: true,
              warnings: [],
            },
          },
          derived_ops: [],
          source_sha256: await computeUtf8Sha256Hex(currentScriptSource),
          script_revision: currentScriptRev,
        });
      }

      if (rawBody?.mode === "preview" && rawBody?.target_scene_revision === 2) {
        if (options?.deferPatch) {
          await new Promise<void>((resolve) => {
            releaseDeferredPatch = resolve;
          });
        }
        const src = String(rawBody.source ?? "");
        const isCommit = rawBody?.commit === true;
        if (isCommit && options?.patchCommitMode === "unpatchable") {
          currentScriptRev += 1;
          return jsonResponse({
            result: {
              applied_ops: 0,
              edits: [],
              patched_source: null,
              rebase_safe: false,
              unpatchable: [
                {
                  reason: "Expression is computed dynamically",
                  field_path: "Ms",
                  entity_id: "mag_1",
                  span: { start: 21, end: 33 },
                  line: 2,
                },
              ],
            },
            derived_ops: [],
            source_sha256: await computeUtf8Sha256Hex(src),
            script_revision: currentScriptRev,
            base_scene_revision: 1,
            target_scene_revision: 2,
            committed: false,
            unpatched_scene_drift: true,
          });
        }
        const idx = src.indexOf("800e3");
        if (idx >= 0) {
          const patched = src.replace("800e3", "840e3");
          const committed = isCommit && options?.patchCommitMode !== "uncommitted";
          if (committed) {
            currentScriptSource = patched;
            currentScriptRev += 1;
          }
          return jsonResponse({
            result: {
              applied_ops: 1,
              edits: [{ byte_start: idx, byte_end: idx + 5, replacement: "840e3" }],
              patched_source: patched,
              rebase_safe: true,
              unpatchable: [],
            },
            derived_ops: [],
            source_sha256: await computeUtf8Sha256Hex(src),
            patched_source_sha256: await computeUtf8Sha256Hex(patched),
            script_revision: committed ? currentScriptRev : currentScriptRev + 1,
            base_scene_revision: 1,
            target_scene_revision: 2,
            ...(isCommit
              ? {
                  committed,
                  unpatched_scene_drift: !committed,
                }
              : {}),
          });
        }
      }

      if (rawBody?.mode === "preview" && rawBody?.target_scene_revision === 3) {
        const src = String(rawBody.source ?? "");
        const isCommit = rawBody?.commit === true;
        const fromToken = src.includes("840e3")
          ? "840e3"
          : src.includes("800e3")
            ? "800e3"
            : null;
        const idx = fromToken ? src.indexOf(fromToken) : -1;
        if (idx >= 0 && fromToken) {
          const patched = src.replace(fromToken, "880e3");
          const committed = isCommit && options?.patchCommitMode !== "uncommitted";
          if (committed) {
            currentScriptSource = patched;
            currentScriptRev += 1;
          }
          return jsonResponse({
            result: {
              applied_ops: 1,
              edits: [{ byte_start: idx, byte_end: idx + 5, replacement: "880e3" }],
              patched_source: patched,
              rebase_safe: true,
              unpatchable: [],
            },
            derived_ops: [],
            source_sha256: await computeUtf8Sha256Hex(src),
            patched_source_sha256: await computeUtf8Sha256Hex(patched),
            script_revision: committed ? currentScriptRev : currentScriptRev + 2,
            base_scene_revision:
              typeof rawBody.base_scene_revision === "number"
                ? rawBody.base_scene_revision
                : 2,
            target_scene_revision: 3,
            ...(isCommit
              ? {
                  committed,
                  unpatched_scene_drift: !committed,
                }
              : {}),
          });
        }
      }

      const rebaseSafe = options?.rebaseSafe ?? false;
      return jsonResponse({
        result: {
          applied_ops: 0,
          edits: [],
          rebase_safe: rebaseSafe,
          rebase_conflicts: rebaseSafe
            ? []
            : [{ kind: "overlap", reason: "Edited script span overlaps pending UI field." }],
        },
        derived_ops: [],
        source_sha256: await computeUtf8Sha256Hex(currentScriptSource),
        script_revision: currentScriptRev,
      });
    }

    if (url.pathname === MODEL_SCRIPT_APPLY_PATH) {
      if (options?.deferApply) {
        await new Promise<void>((resolve) => {
          releaseDeferredApply = resolve;
        });
      }
      currentScriptSource = String(rawBody?.source ?? currentScriptSource);
      currentScriptRev += 1;
      currentSceneRev += 1;
      currentDiskSha = "d".repeat(64);
      currentUnsavedToDisk = true;
      currentDiskDrift = false;
      const sha = await computeUtf8Sha256Hex(currentScriptSource);
      return jsonResponse({
        scene_revision: currentSceneRev,
        script_revision: currentScriptRev,
        script_binding_id: "bind-live-1",
        binding_revision: 1,
        source_sha256: sha,
        disk_sha256: currentDiskSha,
        unsaved_to_disk: currentUnsavedToDisk,
        disk_drift: currentDiskDrift,
        unpatched_scene_drift: false,
        bindings: [],
        dependency_fingerprints: {},
      });
    }

    if (url.pathname === MODEL_SCRIPT_SAVE_PATH) {
      if (options?.saveDiskConflict) {
        return jsonResponse(
          {
            code: "script_disk_conflict",
            error: "script_disk_conflict",
            message: "Modified on disk externally",
            actual_disk_sha256: options.saveDiskConflict.actualSha,
            disk_source: options.saveDiskConflict.diskSource,
          },
          409,
        );
      }
      currentScriptRev += 1;
      const sha = await computeUtf8Sha256Hex(String(rawBody?.source ?? ""));
      if (rawBody?.target === "managed_copy" && options?.managedCopySaveFlags) {
        currentManagedCopyPath = options.managedCopySaveFlags.savedPath;
        currentUnsavedToDisk = options.managedCopySaveFlags.unsavedToDisk;
        currentDiskDrift = options.managedCopySaveFlags.diskDrift;
        return jsonResponse({
          saved_path: options.managedCopySaveFlags.savedPath,
          target: "managed_copy",
          bytes_written: String(rawBody?.source ?? "").length,
          disk_sha256: sha,
          script_revision: currentScriptRev,
          unsaved_to_disk: options.managedCopySaveFlags.unsavedToDisk,
          disk_drift: options.managedCopySaveFlags.diskDrift,
          preserved_line_ending: "lf",
        });
      }
      currentDiskSha = sha;
      currentUnsavedToDisk = false;
      currentDiskDrift = false;
      return jsonResponse({
        saved_path: "/state/sessions/sess-live/sim.py",
        target: rawBody?.target ?? "session_script",
        bytes_written: String(rawBody?.source ?? "").length,
        disk_sha256: sha,
        script_revision: currentScriptRev,
        unsaved_to_disk: false,
        disk_drift: false,
        preserved_line_ending: "lf",
      });
    }

    if (url.pathname === MODEL_SCRIPT_BIND_PATH) {
      currentOrigin = "user_file";
      currentScriptPath = rawBody?.server_path ?? `/home/user/bound_item_${String(rawBody?.workspace_item_id ?? "0")}.py`;
      currentBindingId = `bind-item-${String(rawBody?.workspace_item_id ?? "0")}`;
      currentBindingRev += 1;
      currentScriptRev += 1;
      currentDiskWritePolicy = "explicit_save_only";
      currentDiskSha = "f".repeat(64);
      currentDiskDrift = false;
      return jsonResponse({
        script_binding_id: currentBindingId,
        binding_revision: currentBindingRev,
        script_revision: currentScriptRev,
        disk_sha256: currentDiskSha,
        disk_write_policy: currentDiskWritePolicy,
      });
    }

    if (url.pathname === MODEL_SCRIPT_RESTORE_PATH) {
      if (options?.restoreHistoryExpired) {
        return jsonResponse(
          {
            code: "script_restore_history_expired",
            message:
              "no verified server-owned paired (scene, S2_applied) restore snapshot matches this request",
          },
          409,
        );
      }
      currentScriptSource = String(rawBody?.applied_source ?? currentScriptSource);
      currentScriptRev += 1;
      currentSceneRev += 1;
      return jsonResponse({
        scene_revision: currentSceneRev,
        script_revision: currentScriptRev,
        script_binding_id: currentBindingId,
        binding_revision: currentBindingRev,
        source_sha256: String(rawBody?.applied_source_sha256 ?? ""),
        disk_sha256: "d".repeat(64),
        unsaved_to_disk: true,
        disk_drift: false,
        bindings: [],
      });
    }

    if (url.pathname === MODEL_STUDY_PATH && method === "PATCH") {
      currentSceneRev += 1;
      return jsonResponse({ revision: currentSceneRev });
    }

    if (url.pathname === MODEL_TRANSACTIONS_PATH && method === "POST") {
      currentSceneRev += 1;
      return jsonResponse({
        committed_scene: { objects: [], revision: currentSceneRev },
        scene_revision: currentSceneRev,
        transaction_kind: rawBody?.kind ?? "unknown",
      });
    }

    if (url.pathname === SIMULATION_COMMANDS_PATH && method === "POST") {
      if (options?.failCommandSubmit) {
        return jsonResponse({ code: "runtime_error", message: options.failCommandSubmit }, 500);
      }
      return jsonResponse({ accepted: true, command_id: "cmd-fallback-1" });
    }

    return jsonResponse({ status: "ok" });
  });

  const api = new ControlRoomApi({
    allowLocalAuthoringPin: options?.apiOptions?.allowLocalAuthoringPin,
    authToken: options?.apiOptions?.authToken,
    baseUrl: options?.apiOptions?.baseUrl ?? "http://127.0.0.1:8081",
    expectedApiInstance: options?.apiOptions?.expectedApiInstance,
    fetchImpl: fetchMock,
  });
  const bus = new EventBus<KernelEventMap>();
  const resources = new ResourceInvalidationController(bus);
  const layout = new LayoutController(bus);
  const selection = new SelectionController(bus);
  const pendingForms = new PendingFormRegistry();
  const authoringHistory = new AuthoringHistoryController(api, resources);

  const kernel = {
    api,
    resources,
    bus,
    layout,
    selection,
    pendingForms,
    authoringHistory,
    diagnosticRecorder: { record: vi.fn() },
  } as unknown as KernelApi;

  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  activeMounts.push({ root, host });
  act(() => {
    root.render(
      createElement(
        KernelContext.Provider,
        { value: kernel },
        createElement(ScriptAuthoringSessionBridge),
      ),
    );
  });

    return {
    api,
    authoringHistory,
    bus,
    calls,
    host,
    kernel,
    layout,
    pendingForms,
    resources,
    setServerScript: (next: string) => {
      currentScriptSource = next;
    },
    setServerDiskDrift: (
      drift: boolean,
      sha?: string | null,
      diskSource?: string | null,
    ) => {
      currentDiskDrift = drift;
      if (sha !== undefined) currentDiskSha = sha;
      if (diskSource !== undefined) currentDiskSource = diskSource;
    },
    setServerBinding: (next: {
      readonly scriptPath?: string;
      readonly bindingId?: string;
      readonly bindingRevision?: number;
      readonly scriptRevision?: number;
      readonly diskSha256?: string | null;
      readonly diskWritePolicy?:
        | "direct"
        | "explicit_save_only"
        | "export_copy_only"
        | "host_dialog_required";
    }) => {
      if (next.scriptPath !== undefined) currentScriptPath = next.scriptPath;
      if (next.bindingId !== undefined) currentBindingId = next.bindingId;
      if (next.bindingRevision !== undefined) currentBindingRev = next.bindingRevision;
      if (next.scriptRevision !== undefined) currentScriptRev = next.scriptRevision;
      if (next.diskSha256 !== undefined) currentDiskSha = next.diskSha256;
      if (next.diskWritePolicy !== undefined) {
        currentDiskWritePolicy = next.diskWritePolicy;
      }
      currentOrigin = "user_file";
    },
    hasDeferredApply: () => releaseDeferredApply !== null,
    releaseApply: () => {
      releaseDeferredApply?.();
      releaseDeferredApply = null;
    },
    hasDeferredPatch: () => releaseDeferredPatch !== null,
    releasePatch: () => {
      releaseDeferredPatch?.();
      releaseDeferredPatch = null;
    },
    advanceServerSceneRevision: () => {
      currentSceneRev += 1;
      resources.invalidate(MODEL_SCENE_PATH, currentSceneRev);
    },
  };
}

describe("ScriptAuthoringSessionBridge live wiring (Plan D)", () => {
  it("hydrates dsl_schema.v1 + script source, debounces /analyze, and registers scriptBuffer in PendingFormRegistry even when ScriptEditorModule is unmounted", async () => {
    const { calls, pendingForms } = createBridgeHarness();

    await waitForCondition(
      () =>
        scriptEditorStore.getSnapshot().hydrated &&
        scriptEditorStore.getSnapshot().dslSchema !== null,
      "initial script and dsl_schema hydration",
    );

    expect(scriptEditorStore.getSnapshot().hydrated).toBe(true);
    expect(scriptEditorStore.getSnapshot().dslSchema?.schema_version).toBe("dsl_schema.v1");
    expect(scriptEditorStore.getSnapshot().syncState).toBe("IN_SYNC");
    expect(pendingForms.getTransitionSnapshot().scriptBufferDirtyOwnerCount).toBe(0);

    // Edit buffer without mounting ScriptEditorModule -> BUFFER_AHEAD blocks Compute via PendingFormRegistry (Review Focus #3)
    act(() => {
      scriptEditorStore.dispatchBufferEdit("import fullmag as fm\nm.Ms = 860e3\n", {
        cursorByteOffset: 28,
      });
    });
    expect(scriptEditorStore.getSnapshot().syncState).toBe("BUFFER_AHEAD");
    expect(pendingForms.getTransitionSnapshot().scriptBufferDirtyOwnerCount).toBe(1);
    expect(studyComputeDraftBlockedReason({ pendingForms })).toContain("Python script");

    // Wait past the ~100ms debounce -> fires non-executing /model/script/analyze
    await waitForCondition(
      () =>
        calls.some(
          (c) =>
            c.path === MODEL_SCRIPT_ANALYZE_PATH &&
            String((c.body as { source?: string } | undefined)?.source ?? "").includes("860e3"),
        ) && scriptEditorStore.getSnapshot().analysis !== null,
      "debounced /model/script/analyze",
      60,
    );

    expect(scriptEditorStore.getSnapshot().analysis?.surface).toBe("study_builder");
  });

  it("intercepts BUFFER_AHEAD UI mutation via No-Divergence Fence (Cancel -> ModelMutationCancelledError; Discard -> proceeds)", async () => {
    const { api, calls } = createBridgeHarness({ rebaseSafe: false });
    await waitForCondition(
      () => scriptEditorStore.getSnapshot().hydrated,
      "script hydration",
    );

    act(() => {
      scriptEditorStore.dispatchBufferEdit("import fullmag as fm\nm.Ms = 860e3\n");
    });

    // Trigger guarded UI mutation while BUFFER_AHEAD
    const cancelledMutation = api.model.patchStudy({} as never);
    await waitForCondition(
      () => document.querySelector('[data-slot="no-divergence-fence-dialog"]') !== null,
      "NoDivergenceFenceDialog",
    );

    const dialog = document.querySelector('[data-slot="no-divergence-fence-dialog"]');
    expect(dialog).not.toBeNull();
    const rebaseBtn = dialog?.querySelector<HTMLButtonElement>(
      '[data-fence-choice="disjoint_span_rebase"]',
    );
    expect(rebaseBtn?.disabled).toBe(true);

    // Clicking Cancel aborts the mutation cleanly with ModelMutationCancelledError
    const cancelBtn = dialog?.querySelector<HTMLButtonElement>('[data-fence-choice="cancel"]');
    act(() => {
      cancelBtn?.click();
    });
    await expect(cancelledMutation).rejects.toBeInstanceOf(ModelMutationCancelledError);
    expect(calls.filter((c) => c.path === MODEL_STUDY_PATH)).toHaveLength(0);

    // Trigger again and choose Discard Script Edits -> reverts buffer & allows UI mutation
    const proceededMutation = api.model.patchStudy({} as never);
    await waitForCondition(
      () => document.querySelector('[data-fence-choice="discard_script_edits"]') !== null,
      "Discard Script Edits button",
    );
    const discardBtn = document.querySelector<HTMLButtonElement>(
      '[data-fence-choice="discard_script_edits"]',
    );
    act(() => {
      discardBtn?.click();
    });
    await proceededMutation;
    expect(scriptEditorStore.getSnapshot().syncState).toBe("IN_SYNC");
    expect(calls.filter((c) => c.path === MODEL_STUDY_PATH)).toHaveLength(1);
  });

  it("enforces R3 execute consent on first user_file /apply and wires atomic paired Undo via /script/restore", async () => {
    const { authoringHistory, calls } = createBridgeHarness({ origin: "user_file" });
    await waitForCondition(
      () => scriptEditorStore.getSnapshot().hydrated,
      "script hydration",
    );

    act(() => {
      scriptEditorStore.dispatchBufferEdit("import fullmag as fm\nm.Ms = 910e3\n");
    });

    const applyPromise = invokeScriptApplyToScene();
    await waitForCondition(
      () => document.querySelector('[data-slot="script-execute-consent-dialog"]') !== null,
      "ScriptExecuteConsentDialog",
    );

    // R3 Execute Consent modal opens on first user_file execution
    const consentDialog = document.querySelector('[data-slot="script-execute-consent-dialog"]');
    expect(consentDialog).not.toBeNull();
    const approveBtn = consentDialog?.querySelector<HTMLButtonElement>('[data-r3-action="approve"]');
    act(() => {
      approveBtn?.click();
    });

    const applyResult = await act(async () => applyPromise);
    expect(applyResult.status).toBe("completed");
    expect(scriptEditorStore.getSnapshot().syncState).toBe("IN_SYNC");
    expect(calls.filter((c) => c.path === MODEL_SCRIPT_APPLY_PATH)).toHaveLength(1);
    expect(authoringHistory.canUndo()).toBe(true);

    // Atomic paired Undo restores both SceneDocument and S2_applied via /script/restore
    const undoResult = await act(async () =>
      authoringHistory.undo("session=sess-live&epoch=epoch-1&request_scope_epoch=req-1"),
    );
    expect(undoResult.status).toBe("completed");
    expect(calls.filter((c) => c.path === MODEL_SCRIPT_RESTORE_PATH)).toHaveLength(1);
    expect(scriptEditorStore.getSnapshot().appliedSource).toContain("800e3");
  });

  it("handles 409 script_disk_conflict, Reload from Disk, Keep Buffer, 409 Compute fallback, and Delete Script Impact preview", async () => {
    const { api, bus, calls, setServerScript } = createBridgeHarness({
      saveDiskConflict: {
        actualSha: "f".repeat(64),
        diskSource: "import fullmag as fm\nm.Ms = 750e3\n",
      },
      deletePreviewRefs: 2,
    });
    await waitForCondition(
      () => scriptEditorStore.getSnapshot().hydrated,
      "script hydration",
    );

    // 1. Save hits 409 script_disk_conflict -> marks DISK_CONFLICT with disk_source & revokes consent
    const saveResult = await act(async () => invokeScriptSaveToDisk("session_script"));
    expect(saveResult.status).toBe("failed");
    expect(scriptEditorStore.getSnapshot().diskConflict).toBe(true);
    expect(scriptEditorStore.getSnapshot().diskSource).toContain("750e3");

    // 2. Keep Buffer clears diskConflict while keeping current buffer
    const keepRes = await act(async () => invokeScriptKeepBuffer());
    expect(keepRes.status).toBe("completed");
    expect(scriptEditorStore.getSnapshot().diskConflict).toBe(false);

    // 3. WS disk_changed event marks DISK_CONFLICT & Reload from Disk replaces buffer
    setServerScript("import fullmag as fm\nm.Ms = 750e3\n");
    act(() => {
      bus.emit("script:disk-changed", { revision: 8, sessionId: "sess-live" });
    });
    expect(scriptEditorStore.getSnapshot().diskConflict).toBe(true);
    const reloadRes = await act(async () => invokeScriptReloadFromDisk());
    expect(reloadRes.status).toBe("completed");
    expect(scriptEditorStore.getSnapshot().diskConflict).toBe(false);
    expect(scriptEditorStore.getSnapshot().bufferSource).toContain("750e3");

    // 4. Delete object with 2 script cross-references opens DeleteScriptImpactDialog; Keep for manual edit aborts deletion
    const deletePromise = api.model.commitTransaction({
      kind: "delete_object",
      object_id: "mag_1",
    } as never);
    await waitForCondition(
      () => document.querySelector('[data-slot="delete-script-impact-dialog"]') !== null,
      "DeleteScriptImpactDialog",
    );
    const deleteDialog = document.querySelector('[data-slot="delete-script-impact-dialog"]');
    expect(deleteDialog).not.toBeNull();
    const keepManualBtn = deleteDialog?.querySelector<HTMLButtonElement>(
      '[data-delete-impact-action="keep_manual"]',
    );
    act(() => {
      keepManualBtn?.click();
    });
    await expect(deletePromise).rejects.toBeInstanceOf(ModelMutationCancelledError);

    // 5. 409 script_scene_unpatched_conflict bus event opens ScriptUnpatchedComputeDialog -> Canonical Fallback submits allow_canonical_scene_fallback: true
    act(() => {
      bus.emit("script:unpatched-compute-conflict", {
        command: { kind: "relax" },
        errorMessage: "Unpatched Option-A drift",
        sessionScopeKey: "session=sess-live&epoch=epoch-1&request_scope_epoch=req-1",
      });
    });
    const computeDialog = document.querySelector('[data-slot="script-unpatched-compute-dialog"]');
    expect(computeDialog).not.toBeNull();
    const fallbackBtn = computeDialog?.querySelector<HTMLButtonElement>(
      '[data-compute-conflict-action="canonical_fallback"]',
    );
    await act(async () => {
      fallbackBtn?.click();
      await Promise.resolve();
    });
    await waitForCondition(
      () => calls.some((c) => c.path === SIMULATION_COMMANDS_PATH),
      "canonical scene fallback command submit",
    );
    const cmdSubmit = calls.find((c) => c.path === SIMULATION_COMMANDS_PATH);
    expect(cmdSubmit?.body).toMatchObject({
      kind: "relax",
      allow_canonical_scene_fallback: true,
    });
  });

  it("auto-syncs IN_SYNC UI mutations via surgical /patch when SceneDocument revision advances and supports Disjoint-Span Rebase when rebaseSafe === true", async () => {
    const { api, authoringHistory, advanceServerSceneRevision, calls, resources } =
      createBridgeHarness({
        rebaseSafe: true,
      });
    await waitForCondition(
      () => scriptEditorStore.getSnapshot().hydrated,
      "script hydration",
    );

    // 1. Advance live SceneDocument revision while IN_SYNC -> triggers surgical /patch auto-sync!
    act(() => {
      advanceServerSceneRevision();
    });
    await waitForCondition(
      () => scriptEditorStore.getSnapshot().bufferSource.includes("840e3"),
      "IN_SYNC surgical /patch auto-sync",
    );
    expect(scriptEditorStore.getSnapshot().appliedSource).toContain("840e3");
    expect(scriptEditorStore.getSnapshot().syncState).toBe("IN_SYNC");
    expect(scriptEditorStore.getSnapshot().flashRanges.length).toBeGreaterThan(0);

    // 2. Edit buffer -> BUFFER_AHEAD -> trigger guarded mutation -> Disjoint-Span Rebase enabled when rebaseSafe === true
    act(() => {
      scriptEditorStore.dispatchBufferEdit(
        "import fullmag as fm\nm.Ms = 840e3\n# user note\n",
      );
    });
    const rebasedMutation = api.model.patchStudy({} as never);
    await waitForCondition(
      () => document.querySelector('[data-slot="no-divergence-fence-dialog"]') !== null,
      "NoDivergenceFenceDialog with rebaseSafe=true",
    );
    const rebaseBtn = document.querySelector<HTMLButtonElement>(
      '[data-fence-choice="disjoint_span_rebase"]',
    );
    expect(rebaseBtn?.disabled).toBe(false);
    act(() => {
      rebaseBtn?.click();
    });
    await rebasedMutation;
    expect(calls.filter((c) => c.path === MODEL_STUDY_PATH)).toHaveLength(1);
    // Notify scene resource invalidation for the newly committed revision 3 -> Effect 8 reconciles to BUFFER_AHEAD (NOT DIVERGED!)
    act(() => {
      resources.invalidate(MODEL_SCENE_PATH, 3);
    });
    await waitForCondition(
      () => scriptEditorStore.getSnapshot().bufferSource.includes("880e3"),
      "Disjoint-Span Rebase buffer patch",
    );
    expect(scriptEditorStore.getSnapshot().bufferSource).toContain("# user note");
    expect(scriptEditorStore.getSnapshot().appliedSceneRevision).toBe(2);
    expect(scriptEditorStore.getSnapshot().rebasedSceneRevision).toBe(3);
    expect(scriptEditorStore.getSnapshot().syncState).toBe("BUFFER_AHEAD");
    // Stale rev-2 appliedSource must NOT be attached for rev-3 .fms save or rev-3 paired history
    expect(resolveSyncedAppliedScriptSource({ scene_revision: 3 })).toBeNull();
    expect(authoringHistory.captureCurrentScriptSnapshot()?.sceneRevision).toBe(2);
    // Discarding buffer edits reverts to rev-2 appliedSource -> SCENE_AHEAD (not false IN_SYNC)
    act(() => {
      scriptEditorStore.discardBufferEdits();
    });
    expect(scriptEditorStore.getSnapshot().syncState).toBe("SCENE_AHEAD");
    expect(scriptEditorStore.getSnapshot().rebasedSceneRevision).toBeNull();
  });

  it("preserves consecutive surgical patches across multi-edit scene advances (1 -> 2 -> 3) without stale rev-1 re-hydration (#2)", async () => {
    const { advanceServerSceneRevision } = createBridgeHarness();
    await waitForCondition(
      () => scriptEditorStore.getSnapshot().hydrated,
      "script hydration",
    );

    // UI edit #1 (scene 1 -> 2): 800e3 -> 840e3
    act(() => {
      advanceServerSceneRevision();
    });
    await waitForCondition(
      () => scriptEditorStore.getSnapshot().bufferSource.includes("840e3"),
      "surgical patch #1",
    );
    expect(scriptEditorStore.getSnapshot().appliedSceneRevision).toBe(2);

    // UI edit #2 (scene 2 -> 3): 840e3 -> 880e3 — must NOT revert to rev-1 800e3!
    act(() => {
      advanceServerSceneRevision();
    });
    await waitForCondition(
      () => scriptEditorStore.getSnapshot().bufferSource.includes("880e3"),
      "surgical patch #2",
    );
    expect(scriptEditorStore.getSnapshot().bufferSource).toContain("880e3");
    expect(scriptEditorStore.getSnapshot().appliedSource).toContain("880e3");
    expect(scriptEditorStore.getSnapshot().appliedSceneRevision).toBe(3);
    expect(scriptEditorStore.getSnapshot().syncState).toBe("IN_SYNC");
  });

  it("coalesces rapid burst scene advances (1 -> 2 -> 3) into a single /model/script/patch request (B2-2)", async () => {
    const { advanceServerSceneRevision, calls } = createBridgeHarness();
    await waitForCondition(
      () => scriptEditorStore.getSnapshot().hydrated,
      "script hydration",
    );

    act(() => {
      advanceServerSceneRevision();
      advanceServerSceneRevision();
    });

    await waitForCondition(
      () => scriptEditorStore.getSnapshot().appliedSceneRevision === 3,
      "coalesced surgical patch",
    );
    const patchCalls = calls.filter((c) => c.path.endsWith("/model/script/patch"));
    expect(patchCalls).toHaveLength(1);
    expect(patchCalls[0]?.body).toMatchObject({
      base_scene_revision: 1,
      target_scene_revision: 3,
    });
  });

  it("derives diff.rs-compatible ProposedTargetPaths for material, geometry, study, and transactions (#4)", () => {
    const liveScene = {
      revision: 1,
      objects: [{ id: "mag_1", name: "Free Layer", material_ref: "mat_1" }],
    } as never;
    const bindings = [
      {
        scope: "base",
        entity_id: "mag_1",
        field_path: "Aex",
        span: { start: 0, end: 10 },
        value_span: { start: 6, end: 10 },
        editability: { kind: "literal" as const },
      },
      {
        scope: "base",
        entity_id: "mag_1",
        field_path: "material.Ms",
        span: { start: 11, end: 25 },
        value_span: { start: 18, end: 25 },
        editability: { kind: "literal" as const },
      },
    ];

    const matPaths = deriveProposedTargetPaths(
      {
        method: "PATCH",
        path: MODEL_MATERIAL_PATH,
        params: { path: { material_id: "mat_1" } },
        body: { properties: { ms: 850e3, aex: 13e-12 } },
      },
      { liveScene, bindings },
    );
    expect(matPaths).toEqual([
      { scope: "base", entity_id: "mag_1", field_path: "material.Ms", value: 850e3 },
      { scope: "base", entity_id: "mag_1", field_path: "Aex", value: 13e-12 },
    ]);

    const geomPaths = deriveProposedTargetPaths(
      {
        method: "PATCH",
        path: MODEL_OBJECT_GEOMETRY_PATH,
        params: { path: { object_id: "mag_1" } },
        body: {
          geometry_params: { size: [1e-7, 5e-8, 1e-8] },
          transform: { translation: [1e-9, 0, 0] },
        },
      },
      { liveScene, bindings },
    );
    expect(geomPaths).toEqual([
      {
        scope: "base",
        entity_id: "mag_1",
        field_path: "geometry.size",
        value: [1e-7, 5e-8, 1e-8],
      },
      {
        scope: "base",
        entity_id: "mag_1",
        field_path: "geometry",
        value: [1e-9, 0, 0],
      },
    ]);

    const studyPaths = deriveProposedTargetPaths(
      {
        method: "PATCH",
        path: MODEL_STUDY_PATH,
        body: { requested_backend: "fem", requested_device: "gpu" },
      },
      { liveScene, bindings },
    );
    expect(studyPaths).toEqual([
      { scope: "base", entity_id: null, field_path: "study.backend", value: "fem" },
      { scope: "base", entity_id: null, field_path: "study.device", value: "gpu" },
    ]);

    const txMatPaths = deriveProposedTargetPaths(
      {
        method: "POST",
        path: MODEL_TRANSACTIONS_PATH,
        body: {
          kind: "patch_material",
          material_id: "mat_1",
          patch: { properties: { aex: 15e-12 } },
        },
      },
      { liveScene, bindings },
    );
    expect(txMatPaths).toEqual([
      { scope: "base", entity_id: "mag_1", field_path: "Aex", value: 15e-12 },
    ]);
  });

  it("preserves bound diskSha256/diskSource/unsavedToDisk/diskConflict on managed_copy export and syncs paired Undo script_revision after Save (#5, #6)", async () => {
    const { authoringHistory, calls } = createBridgeHarness({
      origin: "generated",
      managedCopySaveFlags: {
        savedPath: "/state/managed/sim_copy.py",
        unsavedToDisk: true,
        diskDrift: true,
      },
    });
    await waitForCondition(
      () => scriptEditorStore.getSnapshot().hydrated,
      "script hydration",
    );

    const originalDiskSha = scriptEditorStore.getSnapshot().diskSha256;
    act(() => {
      scriptEditorStore.dispatchBufferEdit("import fullmag as fm\nm.Ms = 920e3\n");
    });
    const applyRes = await act(async () => invokeScriptApplyToScene());
    expect(applyRes.status).toBe("completed");

    // 1. Export managed_copy preserves bound diskSha256 & respects server unsaved_to_disk / disk_drift flags (#5)
    const managedRes = await act(async () => invokeScriptSaveToDisk("managed_copy"));
    expect(managedRes.status).toBe("completed");
    const managedCall = calls.find(
      (c) =>
        c.path === MODEL_SCRIPT_SAVE_PATH &&
        (c.body as { target?: string } | undefined)?.target === "managed_copy",
    );
    expect((managedCall?.body as { expected_disk_sha256?: unknown } | undefined)?.expected_disk_sha256).toBeNull();
    expect(scriptEditorStore.getSnapshot().managedCopyPath).toBe("/state/managed/sim_copy.py");
    expect(scriptEditorStore.getSnapshot().diskSha256).toBe("d".repeat(64));
    expect(scriptEditorStore.getSnapshot().unsavedToDisk).toBe(true);
    expect(scriptEditorStore.getSnapshot().diskConflict).toBe(true);
    expect(originalDiskSha).not.toBeNull();

    // 2. Session Save bumps script_revision without changing scene_revision; paired Undo sends updated expected_script_revision (#6)
    const saveRes = await act(async () =>
      invokeScriptSaveToDisk("session_script", undefined, { forceOverwrite: true }),
    );
    expect(saveRes.status).toBe("completed");
    const revAfterSave = scriptEditorStore.getSnapshot().scriptRevision;

    const undoRes = await act(async () =>
      authoringHistory.undo("session=sess-live&epoch=epoch-1&request_scope_epoch=req-1"),
    );
    expect(undoRes.status).toBe("completed");
    const restoreCall = calls.find((c) => c.path === MODEL_SCRIPT_RESTORE_PATH);
    expect(
      (restoreCall?.body as { expected_script_revision?: number } | undefined)
        ?.expected_script_revision,
    ).toBe(revAfterSave);
  });

  it("enforces RUN_LOCKED for paused solver / lifecycle.solver, aborts superseded concurrent fence prompts, and surfaces fallback errors (#7, #8)", async () => {
    // Unit verification for paused state (#7)
    expect(resolveRunLockStatus("paused", "idle").locked).toBe(true);
    expect(resolveRunLockStatus("paused", "idle").reason).toContain("paused");
    expect(resolveRunLockStatus("idle", "paused").locked).toBe(true);
    expect(resolveRunLockStatus("idle", "paused").reason).toContain("paused");

    const { api, bus } = createBridgeHarness({
      solverState: "idle",
      lifecycleSolverState: "paused",
      failCommandSubmit: "Backend compute queue rejected fallback",
    });
    await waitForCondition(
      () =>
        scriptEditorStore.getSnapshot().hydrated &&
        scriptEditorStore.getSnapshot().runLocked,
      "hydrated & RUN_LOCKED from lifecycle.solver=paused",
    );
    expect(scriptEditorStore.getSnapshot().runLocked).toBe(true);
    expect(scriptEditorStore.getSnapshot().runLockedReason).toContain("paused");

    // Apply fails closed while RUN_LOCKED
    const lockedApply = await act(async () => invokeScriptApplyToScene());
    expect(lockedApply.status).toBe("failed");

    // Concurrent guarded mutations never strand the superseded Promise (#8)
    act(() => {
      scriptEditorStore.dispatchBufferEdit("import fullmag as fm\nm.Ms = 950e3\n");
    });
    const firstMutation = api.model.patchStudy({} as never);
    await waitForCondition(
      () =>
        document
          .querySelector('[data-slot="no-divergence-fence-dialog"]')
          ?.textContent?.includes("PATCH study") ?? false,
      "first fence dialog",
    );
    let secondMutation!: Promise<unknown>;
    await act(async () => {
      secondMutation = api.model.commitTransaction({
        kind: "patch_material",
        material_id: "mat_1",
        patch: { properties: { ms: 900e3 } },
      } as never);
      await expect(firstMutation).rejects.toBeInstanceOf(ModelMutationCancelledError);
    });
    await waitForCondition(
      () =>
        document
          .querySelector('[data-slot="no-divergence-fence-dialog"]')
          ?.textContent?.includes("patch material") ?? false,
      "second fence dialog rendered",
    );
    const cancelSecond = document.querySelector<HTMLButtonElement>(
      '[data-fence-choice="cancel"]',
    );
    act(() => {
      cancelSecond?.click();
    });
    await expect(secondMutation).rejects.toBeInstanceOf(ModelMutationCancelledError);

    // Fallback submit error is caught cleanly and surfaced in ScriptUnpatchedComputeDialog (#8)
    act(() => {
      bus.emit("script:unpatched-compute-conflict", {
        command: { kind: "relax" },
        errorMessage: "Option-A unpatched drift",
        sessionScopeKey: "session=sess-live&epoch=epoch-1&request_scope_epoch=req-1",
      });
    });
    const fallbackBtn = document.querySelector<HTMLButtonElement>(
      '[data-compute-conflict-action="canonical_fallback"]',
    );
    expect(fallbackBtn).not.toBeNull();
    await act(async () => {
      fallbackBtn?.click();
      await Promise.resolve();
    });
    await waitForCondition(
      () => document.querySelector('[data-slot="unpatched-compute-error"]') !== null,
      "unpatched compute fallback error alert",
    );
    expect(
      document.querySelector('[data-slot="unpatched-compute-error"]')?.textContent,
    ).toContain("Backend compute queue rejected fallback");
  });

  it("pairs ordinary UI Inspector mutations in AuthoringHistoryController so global Ctrl+Z/Ctrl+Y invoke /model/script/restore (Important #5)", async () => {
    const { api, authoringHistory, calls, resources } = createBridgeHarness({
      origin: "generated",
    });
    await waitForCondition(
      () => scriptEditorStore.getSnapshot().hydrated,
      "script hydration",
    );

    const scopeKey = "session=sess-live&epoch=epoch-1&request_scope_epoch=req-1";
    await act(async () => {
      await runAuthoringMutationWithHistory(
        {
          api,
          authoringHistory,
          resourceData: {},
          selection: undefined,
          sessionScopeKey: scopeKey,
          isCurrentSessionScope: () => true,
        },
        "Patch material Ms",
        async () => {
          const resp = await api.model.commitTransaction({
            kind: "patch_material",
            material_id: "mat_1",
            patch: { properties: { ms: 840e3 } },
          } as never);
          resources.invalidate(MODEL_SCENE_PATH, resp.scene_revision);
          return resp;
        },
      );
    });

    // Wait for Effect 8 surgical /patch to update buffer + attach scriptAfter to history entry
    await waitForCondition(
      () => scriptEditorStore.getSnapshot().appliedSource.includes("840e3"),
      "surgical patch attached after UI mutation",
    );

    // Global Undo invokes atomic /model/script/restore (NOT scene-only replace_scene)
    const undoRes = await act(async () => authoringHistory.undo(scopeKey));
    expect(undoRes.status).toBe("completed");
    expect(calls.filter((c) => c.path === MODEL_SCRIPT_RESTORE_PATH)).toHaveLength(1);
    expect(
      calls.filter(
        (c) =>
          c.path === MODEL_TRANSACTIONS_PATH &&
          (c.body as { kind?: string } | undefined)?.kind === "replace_scene",
      ),
    ).toHaveLength(0);
    expect(scriptEditorStore.getSnapshot().appliedSource).toContain("800e3");

    // Global Redo also invokes atomic /model/script/restore restoring the patched 840e3 script
    const redoRes = await act(async () => authoringHistory.redo(scopeKey));
    expect(redoRes.status).toBe("completed");
    expect(calls.filter((c) => c.path === MODEL_SCRIPT_RESTORE_PATH)).toHaveLength(2);
    expect(scriptEditorStore.getSnapshot().appliedSource).toContain("840e3");
  });

  it("keeps scriptBuffer owner registered throughout async Apply and completes PendingFormRegistry.prepareTransition cleanly (WIP #2)", async () => {
    const { hasDeferredApply, pendingForms, releaseApply } = createBridgeHarness({
      origin: "generated",
      deferApply: true,
    });
    await waitForCondition(
      () => scriptEditorStore.getSnapshot().hydrated,
      "script hydration",
    );

    const unregisterSpy = vi.spyOn(pendingForms, "unregister");
    act(() => {
      scriptEditorStore.dispatchBufferEdit("import fullmag as fm\nm.Ms = 930e3\n");
    });

    // 1. Direct Apply keeps owner registered while isApplying === true (ZERO unregister calls)
    const applyPromise = invokeScriptApplyToScene();
    await waitForCondition(
      () =>
        hasDeferredApply() &&
        pendingForms.getTransitionSnapshot().scriptBufferApplyingOwnerCount === 1,
      "scriptBuffer applying state",
    );
    expect(unregisterSpy).not.toHaveBeenCalled();
    expect(pendingForms.getTransitionSnapshot().registeredCount).toBe(1);
    expect(
      pendingForms.evaluateTransition({ applyPendingChanges: false }),
    ).toMatchObject({ status: "blocked" });

    act(() => {
      releaseApply();
    });
    const applyRes = await act(async () => applyPromise);
    expect(applyRes.status).toBe("completed");
    expect(unregisterSpy).not.toHaveBeenCalled();

    // 2. prepareTransition({ applyPendingChanges: true }) (Open Project / New Problem) adopts clean post-Apply state without aborting
    act(() => {
      scriptEditorStore.dispatchBufferEdit("import fullmag as fm\nm.Ms = 960e3\n");
    });
    const prepPromise = pendingForms.prepareTransition({
      applyPendingChanges: true,
    });
    await waitForCondition(
      () => hasDeferredApply() && pendingForms.getTransitionSnapshot().preparing,
      "transition preparation in-flight apply",
    );
    await act(async () => {
      releaseApply();
      await Promise.resolve();
    });
    const guard = await act(async () => prepPromise);
    expect(() => guard.assertCurrent()).not.toThrow();
    guard.release();
    expect(unregisterSpy).not.toHaveBeenCalled();
  });

  it("handles PatchObjectGeometry/CommitObjectTransform target paths, preserves rebased scene rev on same-rev disk_drift, and keeps appliedSource untouched on Reload from Disk (#265 Minors + Reload)", async () => {
    // 1. #265 Minor #2: PatchObjectGeometry (nested geometry/transform) & CommitObjectTransform
    const geomTxPaths = deriveProposedTargetPaths({
      method: "POST",
      path: MODEL_TRANSACTIONS_PATH,
      body: {
        kind: "patch_object_geometry",
        object_id: "mag_1",
        geometry: { geometry_params: { size: [2e-7, 1e-7, 2e-8] } },
        transform: { translation: [5e-9, 0, 0] },
      },
    });
    expect(geomTxPaths).toEqual([
      {
        scope: "base",
        entity_id: "mag_1",
        field_path: "geometry.size",
        value: [2e-7, 1e-7, 2e-8],
      },
      {
        scope: "base",
        entity_id: "mag_1",
        field_path: "geometry",
        value: [5e-9, 0, 0],
      },
    ]);

    const transformTxPaths = deriveProposedTargetPaths({
      method: "POST",
      path: MODEL_TRANSACTIONS_PATH,
      body: {
        kind: "commit_object_transform",
        object_id: "mag_1",
        transform: { translation: [1e-8, 0, 0], rotation: [0, 0, 0.5] },
      },
    });
    expect(transformTxPaths).toEqual([
      {
        scope: "base",
        entity_id: "mag_1",
        field_path: "geometry",
        value: [1e-8, 0, 0],
      },
      {
        scope: "base",
        entity_id: "mag_1",
        field_path: "transform.rotation",
        value: [0, 0, 0.5],
      },
    ]);

    // 2. Same-rev disk_drift does NOT regress locally rebased appliedSceneRevision (#265 Minor #1)
    //    AND Reload from Disk loads diskSource into buffer while preserving S2_applied (BUFFER_AHEAD + R3 consent required)
    const { bus, setServerDiskDrift } = createBridgeHarness({
      origin: "user_file",
      saveDiskConflict: {
        actualSha: "e".repeat(64),
        diskSource: "import fullmag as fm\nm.Ms = 710e3\n",
      },
    });
    await waitForCondition(
      () => scriptEditorStore.getSnapshot().hydrated,
      "script hydration",
    );

    // Simulate a locally rebased buffer ahead at scene_revision 2 (same script_revision 1)
    act(() => {
      scriptEditorStore.dispatchBufferEdit("import fullmag as fm\nm.Ms = 800e3\n# draft\n");
      scriptEditorStore.applyRebasedBufferPatch({
        expectedBufferRevision: scriptEditorStore.getSnapshot().bufferRevision,
        edits: [],
        rebasedSceneRevision: 2,
      });
    });
    expect(scriptEditorStore.getSnapshot().appliedSceneRevision).toBe(1);
    expect(scriptEditorStore.getSnapshot().rebasedSceneRevision).toBe(2);

    // Same script_revision=1 refetch with disk_drift=true preserves rebasedSceneRevision=2!
    setServerDiskDrift(true, "e".repeat(64));
    act(() => {
      bus.emit("script:disk-changed", { revision: 10, sessionId: "sess-live" });
    });
    await waitForCondition(
      () => scriptEditorStore.getSnapshot().diskSha256 === "e".repeat(64),
      "same-rev disk_drift markDiskConflict",
    );
    expect(scriptEditorStore.getSnapshot().appliedSceneRevision).toBe(1);
    expect(scriptEditorStore.getSnapshot().rebasedSceneRevision).toBe(2);

    // Capture diskSource via 409 conflict, then Reload from Disk -> bufferSource gets diskSource, appliedSource stays S2_applied!
    const saveConflict = await act(async () => invokeScriptSaveToDisk("session_script"));
    expect(saveConflict.status).toBe("failed");
    const reloadRes = await act(async () => invokeScriptReloadFromDisk());
    expect(reloadRes.status).toBe("completed");
    expect(scriptEditorStore.getSnapshot().bufferSource).toContain("710e3");
    expect(scriptEditorStore.getSnapshot().appliedSource).toContain("800e3");
    expect(scriptEditorStore.getSnapshot().rebasedSceneRevision).toBeNull();
    expect(scriptEditorStore.getSnapshot().syncState).toBe("BUFFER_AHEAD");
    expect(scriptEditorStore.getSnapshot().diskConflict).toBe(false);
  });

  it("sends commit: true on IN_SYNC auto-sync /patch (without ops/proposed_target_paths), commits only when committed === true, and enters SCENE_AHEAD_UNPATCHED on unpatchable/uncommitted responses (#253 Critical #1)", async () => {
    // 1. Clean IN_SYNC commit: true path
    const clean = createBridgeHarness({ patchCommitMode: "commit" });
    await waitForCondition(
      () => scriptEditorStore.getSnapshot().hydrated,
      "script hydration (clean commit)",
    );

    act(() => {
      clean.advanceServerSceneRevision();
    });
    await waitForCondition(
      () =>
        scriptEditorStore.getSnapshot().appliedSceneRevision === 2 &&
        scriptEditorStore.getSnapshot().syncState === "IN_SYNC",
      "commit: true surgical patch sync",
    );

    const patchCall = clean.calls.find((c) => c.path === MODEL_SCRIPT_PATCH_PATH);
    expect(patchCall?.body).toMatchObject({
      mode: "preview",
      commit: true,
      base_scene_revision: 1,
      target_scene_revision: 2,
    });
    expect(
      (patchCall?.body as Record<string, unknown> | undefined)?.ops,
    ).toBeUndefined();
    expect(
      (patchCall?.body as Record<string, unknown> | undefined)
        ?.proposed_target_paths,
    ).toBeUndefined();
    expect(scriptEditorStore.getSnapshot().appliedSource).toContain("840e3");
    expect(scriptEditorStore.getSnapshot().scriptRevision).toBe(2);

    // Tear down first mount before testing unpatchable/uncommitted modes
    for (const item of activeMounts.splice(0)) {
      act(() => {
        item.root.unmount();
      });
      item.host.remove();
    }
    scriptEditorStore.resetForSessionChange(null, { resetPreferences: true });

    // 2. Unpatchable drift (`unpatched_scene_drift: true`, `committed: false`) -> SCENE_AHEAD_UNPATCHED (never IN_SYNC!),
    //    AND scriptEditorStore.scriptRevision advances so subsequent Apply sends fresh expected_script_revision (#315 #1)
    const unpatchable = createBridgeHarness({
      origin: "generated",
      patchCommitMode: "unpatchable",
    });
    await waitForCondition(
      () => scriptEditorStore.getSnapshot().hydrated,
      "script hydration (unpatchable)",
    );
    act(() => {
      unpatchable.advanceServerSceneRevision();
    });
    await waitForCondition(
      () => scriptEditorStore.getSnapshot().syncState === "SCENE_AHEAD_UNPATCHED",
      "SCENE_AHEAD_UNPATCHED on unpatchable commit",
    );
    expect(scriptEditorStore.getSnapshot().appliedSceneRevision).toBe(1);
    expect(scriptEditorStore.getSnapshot().appliedSource).toContain("800e3");
    expect(scriptEditorStore.getSnapshot().unpatchedItems).toHaveLength(1);
    expect(scriptEditorStore.getSnapshot().scriptRevision).toBe(2);

    act(() => {
      scriptEditorStore.dispatchBufferEdit("import fullmag as fm\nm.Ms = 845e3\n");
    });
    const applyAfterUnpatchable = await act(async () => invokeScriptApplyToScene());
    expect(applyAfterUnpatchable.status).toBe("completed");
    const applyCall = unpatchable.calls.find(
      (c) => c.path === MODEL_SCRIPT_APPLY_PATH,
    );
    expect(
      (applyCall?.body as { expected_script_revision?: number } | undefined)
        ?.expected_script_revision,
    ).toBe(2);

    for (const item of activeMounts.splice(0)) {
      act(() => {
        item.root.unmount();
      });
      item.host.remove();
    }
    scriptEditorStore.resetForSessionChange(null, { resetPreferences: true });

    // 3. Uncommitted (`committed: false`) -> NEVER shows IN_SYNC!
    const uncommitted = createBridgeHarness({ patchCommitMode: "uncommitted" });
    await waitForCondition(
      () => scriptEditorStore.getSnapshot().hydrated,
      "script hydration (uncommitted)",
    );
    act(() => {
      uncommitted.advanceServerSceneRevision();
    });
    await waitForCondition(
      () => uncommitted.calls.some((c) => c.path === MODEL_SCRIPT_PATCH_PATH),
      "uncommitted patch request",
    );
    await waitForCondition(
      () => scriptEditorStore.getSnapshot().syncState === "SCENE_AHEAD_UNPATCHED",
      "SCENE_AHEAD_UNPATCHED when committed !== true",
    );
    expect(scriptEditorStore.getSnapshot().appliedSceneRevision).toBe(1);
    expect(scriptEditorStore.getSnapshot().appliedSource).toContain("800e3");

    for (const item of activeMounts.splice(0)) {
      act(() => {
        item.root.unmount();
      });
      item.host.remove();
    }
    scriptEditorStore.resetForSessionChange(null, { resetPreferences: true });

    // 4. Mid-flight user buffer edit during committed /patch triggers refetchScript() so
    //    scriptEditorStore adopts newly committed S2_applied/scriptRevision while keeping dirty buffer (#315 #2)
    const midFlight = createBridgeHarness({
      origin: "generated",
      patchCommitMode: "commit",
      deferPatch: true,
    });
    await waitForCondition(
      () => scriptEditorStore.getSnapshot().hydrated,
      "script hydration (mid-flight patch)",
    );
    act(() => {
      midFlight.advanceServerSceneRevision();
    });
    await waitForCondition(
      () => midFlight.hasDeferredPatch(),
      "deferred commit: true /patch in-flight",
    );
    const midFlightUserSource =
      "import fullmag as fm\nm.Ms = 800e3\n# typed mid-flight\n";
    act(() => {
      scriptEditorStore.dispatchBufferEdit(midFlightUserSource);
    });
    await act(async () => {
      midFlight.releasePatch();
      await Promise.resolve();
    });
    await waitForCondition(
      () =>
        scriptEditorStore.getSnapshot().appliedSource.includes("840e3") &&
        scriptEditorStore.getSnapshot().scriptRevision === 2 &&
        scriptEditorStore.getSnapshot().appliedSceneRevision === 2,
      "refetchScript reconciles committed S2_applied after mid-flight edit",
    );
    expect(scriptEditorStore.getSnapshot().bufferSource).toBe(midFlightUserSource);
    expect(scriptEditorStore.getSnapshot().syncState).toBe("BUFFER_AHEAD");
  });

  it("hydrates ScriptSourceResponse.disk_source on WS disk_changed for immediate Compare Diff, reloads disk_source into buffer keeping S2_applied untouched, and fails closed when disk_source is null (#253 Critical #3)", async () => {
    const externalDiskSource = "import fullmag as fm\nm.Ms = 620e3\n# edited outside\n";
    const { bus, setServerDiskDrift } = createBridgeHarness({
      origin: "user_file",
    });
    await waitForCondition(
      () => scriptEditorStore.getSnapshot().hydrated,
      "script hydration",
    );

    // 1. WS disk_changed refetches GET /model/script with disk_drift=true & disk_source populated -> Compare Diff works immediately!
    setServerDiskDrift(true, "c".repeat(64), externalDiskSource);
    act(() => {
      bus.emit("script:disk-changed", { revision: 2, sessionId: "sess-live" });
    });
    await waitForCondition(
      () => scriptEditorStore.getSnapshot().diskSource === externalDiskSource,
      "disk_source populated on WS disk_changed",
    );
    expect(scriptEditorStore.getSnapshot().diskConflict).toBe(true);
    expect(scriptEditorStore.getSnapshot().appliedSource).toContain("800e3");

    // 2. Reload from Disk loads real disk_source into bufferSource while preserving S2_applied (BUFFER_AHEAD + consent cleared)
    const reloadOk = await act(async () => invokeScriptReloadFromDisk());
    expect(reloadOk.status).toBe("completed");
    expect(scriptEditorStore.getSnapshot().bufferSource).toBe(externalDiskSource);
    expect(scriptEditorStore.getSnapshot().appliedSource).toContain("800e3");
    expect(scriptEditorStore.getSnapshot().syncState).toBe("BUFFER_AHEAD");
    expect(scriptEditorStore.getSnapshot().diskConflict).toBe(false);

    // 3. Fail closed when disk_drift === true and disk_source is null (e.g. >8 MiB / unreadable)
    setServerDiskDrift(true, "d".repeat(64), null);
    act(() => {
      bus.emit("script:disk-changed", { revision: 3, sessionId: "sess-live" });
    });
    await waitForCondition(
      () => scriptEditorStore.getSnapshot().diskSha256 === "d".repeat(64),
      "disk_drift with null disk_source",
    );
    expect(scriptEditorStore.getSnapshot().diskSource).toBeNull();
    const reloadFailed = await act(async () => invokeScriptReloadFromDisk());
    expect(reloadFailed.status).toBe("failed");
    expect(reloadFailed.message).toContain("unavailable");
  });

  it.each(["valid", "stale", "truncated", "dirty", "changed", "typing", "lost reply"])(
    "stages a verified session file without running it or losing edits (%s)",
    async (scenario) => {
      const pin = "local-authoring-test";
      window.__TAURI__ = { core: { invoke: vi.fn(async () => pin) as never } };
      const { api, calls, bus } = createBridgeHarness({
        apiOptions: { allowLocalAuthoringPin: scenario === "valid" },
      });
      await waitForCondition(() => scriptEditorStore.getSnapshot().hydrated, "script hydration");
      const entry = { absolute_path: "/state/sessions/sess-live/model.py", relative_path: "model.py" };
      const contents = "study.domain_mesh(mesh_path)";
      const prev = scriptEditorStore.getSnapshot().bufferSource;
      const scope = "session=sess-live&epoch=epoch-1&request_scope_epoch=req-1";
      const read = vi.spyOn(api.sessionFiles, "readText").mockResolvedValue({
        ...entry,
        content: contents,
        name: "model.py",
        size_bytes: contents.length,
        truncated: scenario === "truncated",
        sha256: (scenario === "changed" ? "a" : "f").repeat(64),
      });
      const open = getScriptEditorHostActions().bindSessionScript!;
      if (scenario === "dirty") act(() => { scriptEditorStore.dispatchBufferEdit("# keep"); });
      if (scenario === "lost reply") {
        const post = api.model.bindScript.bind(api.model);
        vi.spyOn(api.model, "bindScript").mockImplementationOnce(async (input, options) => {
          await post(input, options);
          throw new Error("Missing response");
        });
      }
      if (scenario === "typing") {
        const original = api.model.getScript.bind(api.model);
        vi.spyOn(api.model, "getScript").mockImplementationOnce(async (options) => {
          act(() => {
            scriptEditorStore.dispatchBufferEdit("# keep");
            bus.emit("script:disk-changed", { revision: 2, sessionId: "sess-live" });
          });
          await waitForCondition(() => scriptEditorStore.getSnapshot().bindingRevision === 2, "WS binding");
          return original(options);
        });
      }
      const result = await act(async () => open(entry, "sess-live", scenario === "stale" ? "old" : scope));
      const posted = calls.find((call) => call.path === MODEL_SCRIPT_BIND_PATH);
      expect(calls.some((call) => call.path === MODEL_SCRIPT_APPLY_PATH)).toBe(false);
      if (scenario === "valid" || scenario === "lost reply") {
        expect(result).toMatchObject({ status: "completed" });
        expect(read).toHaveBeenCalledWith("model.py", { sessionScopeKey: scope });
        expect(posted?.body).toEqual({ server_path: entry.absolute_path });
        expect(posted?.headers.get(SCRIPT_AUTHORING_PIN_HEADER)).toBe(scenario === "valid" ? pin : null);
        expect(scriptEditorStore.getSnapshot()).toMatchObject({
          appliedSource: prev,
          bufferSource: contents,
          scriptPath: entry.absolute_path,
          syncState: "BUFFER_AHEAD",
          unsavedToDisk: false,
        });
      } else {
        expect(result.status).toBe("failed");
        expect(scriptEditorStore.getSnapshot().bufferSource).toBe(
          scenario === "dirty" || scenario === "typing" ? "# keep" : prev,
        );
        if (scenario === "changed" || scenario === "typing") {
          expect(posted?.headers.get(SCRIPT_AUTHORING_PIN_HEADER)).toBeNull();
          const save = await act(async () => invokeScriptSaveToDisk());
          expect(save.status).toBe("failed");
          expect(calls.some((call) => call.path === MODEL_SCRIPT_SAVE_PATH)).toBe(false);
          const apply = await act(async () => invokeScriptApplyToScene());
          expect(apply.status).toBe("failed");
          expect(calls.some((call) => call.path === MODEL_SCRIPT_APPLY_PATH)).toBe(false);
        } else {
          expect(posted).toBeUndefined();
        }
      }
    },
  );

  it("refreshes GET /model/script immediately after host_dialog_required Save & Bind without double-binding when desktop confirmed, falls back to /model/script/bind when unconfirmed, and preserves dirty buffer edits", async () => {
    const { calls, setServerBinding } = createBridgeHarness({
      origin: "generated",
      diskWritePolicy: "host_dialog_required",
    });
    await waitForCondition(
      () => scriptEditorStore.getSnapshot().hydrated,
      "script hydration (host_dialog_required)",
    );
    expect(scriptEditorStore.getSnapshot().diskWritePolicy).toBe(
      "host_dialog_required",
    );

    // Edit buffer before Save & Bind -> dirty edits must NOT be clobbered by rebind refresh
    const dirtySource = "import fullmag as fm\nm.Ms = 950e3\n# unsaved edit\n";
    act(() => {
      scriptEditorStore.dispatchBufferEdit(dirtySource);
    });

    // Case A: Modern desktop already confirmed POST /model/script/bind over loopback
    const invokeSpy = vi.fn(async (command: string) => {
      if (command === "script_save_and_bind") {
        setServerBinding({
          scriptPath: "/home/user/bound_desktop.py",
          bindingId: "bind-desktop-42",
          bindingRevision: 2,
          scriptRevision: 2,
          diskSha256: "e".repeat(64),
          diskWritePolicy: "explicit_save_only",
        });
        return {
          id: 42,
          kind: "script",
          path: "/home/user/bound_desktop.py",
          name: "bound_desktop.py",
          status: "ready",
        };
      }
      return null;
    });
    window.__TAURI__ = { core: { invoke: invokeSpy as never } };

    const desktopRes = await act(async () =>
      invokeScriptSaveToDisk("session_script"),
    );
    expect(desktopRes.status).toBe("completed");
    expect(calls.filter((c) => c.path === MODEL_SCRIPT_BIND_PATH)).toHaveLength(0);
    expect(scriptEditorStore.getSnapshot().scriptBindingId).toBe("bind-desktop-42");
    expect(scriptEditorStore.getSnapshot().bindingRevision).toBe(2);
    expect(scriptEditorStore.getSnapshot().diskWritePolicy).toBe(
      "explicit_save_only",
    );
    expect(scriptEditorStore.getSnapshot().diskSha256).toBe("e".repeat(64));
    expect(scriptEditorStore.getSnapshot().bufferSource).toBe(dirtySource);
    expect(scriptEditorStore.getSnapshot().syncState).toBe("BUFFER_AHEAD");

    // Case B: Desktop did NOT confirm bind yet -> renderer invokes POST /model/script/bind once & refreshes
    for (const item of activeMounts.splice(0)) {
      act(() => {
        item.root.unmount();
      });
      item.host.remove();
    }
    scriptEditorStore.resetForSessionChange(null, { resetPreferences: true });

    const fallback = createBridgeHarness({
      origin: "generated",
      diskWritePolicy: "host_dialog_required",
    });
    await waitForCondition(
      () => scriptEditorStore.getSnapshot().hydrated,
      "script hydration (fallback bind)",
    );
    const fallbackInvokeSpy = vi.fn(async (command: string) => {
      if (command === "script_save_and_bind") {
        return {
          id: 77,
          kind: "script",
          path: "/home/user/bound_item_77.py",
          name: "bound_item_77.py",
          status: "ready",
        };
      }
      return null;
    });
    window.__TAURI__ = { core: { invoke: fallbackInvokeSpy as never } };

    const fallbackRes = await act(async () =>
      invokeScriptSaveToDisk("session_script"),
    );
    expect(fallbackRes.status).toBe("completed");
    const bindCalls = fallback.calls.filter(
      (c) => c.path === MODEL_SCRIPT_BIND_PATH,
    );
    expect(bindCalls).toHaveLength(1);
    expect(bindCalls[0]?.body).toEqual({ workspace_item_id: "77" });
    expect(scriptEditorStore.getSnapshot().scriptBindingId).toBe("bind-item-77");
    expect(scriptEditorStore.getSnapshot().bindingRevision).toBe(2);
    expect(scriptEditorStore.getSnapshot().diskWritePolicy).toBe(
      "explicit_save_only",
    );
  });

  it("surfaces a clean readable error without unhandled rejection when /model/script/restore returns 409 script_restore_history_expired", async () => {
    const { authoringHistory, calls } = createBridgeHarness({
      origin: "generated",
      restoreHistoryExpired: true,
    });
    await waitForCondition(
      () => scriptEditorStore.getSnapshot().hydrated,
      "script hydration",
    );

    act(() => {
      scriptEditorStore.dispatchBufferEdit("import fullmag as fm\nm.Ms = 930e3\n");
    });
    const applyRes = await act(async () => invokeScriptApplyToScene());
    expect(applyRes.status).toBe("completed");
    expect(authoringHistory.canUndo()).toBe(true);

    const undoRes = await act(async () =>
      authoringHistory.undo(
        "session=sess-live&epoch=epoch-1&request_scope_epoch=req-1",
      ),
    );
    expect(calls.filter((c) => c.path === MODEL_SCRIPT_RESTORE_PATH)).toHaveLength(1);
    expect(undoRes.status).toBe("failed");
    expect(undoRes.message).toContain("expired");
    expect(undoRes.message).toContain("Re-apply");
    expect(authoringHistory.getSnapshot().pending).toBe(false);
    expect(authoringHistory.canUndo()).toBe(true);
  });

  it("regenerates generated scratch scripts via POST /model/syncs on Sync instead of blindly applying a stale rev-1 buffer, and refuses stale apply on untouched user_file", async () => {
    // 1. Generated scratch session in SCENE_AHEAD_UNPATCHED with untouched buffer:
    //    `invokeScriptSyncUnpatched()` must call POST /model/syncs (NOT POST /model/script/apply!)
    const gen = createBridgeHarness({
      origin: "generated",
      initialSource: 'import fullmag as fm\nstudy = fm.study("empty")\n',
      patchCommitMode: "unpatchable",
    });
    await waitForCondition(
      () => scriptEditorStore.getSnapshot().hydrated,
      "generated scratch hydration",
    );
    act(() => {
      gen.advanceServerSceneRevision();
    });
    await waitForCondition(
      () => scriptEditorStore.getSnapshot().syncState === "SCENE_AHEAD_UNPATCHED",
      "generated scratch SCENE_AHEAD_UNPATCHED",
    );

    const syncRes = await act(async () => invokeScriptSyncUnpatched());
    expect(syncRes.status).toBe("completed");
    expect(gen.calls.filter((c) => c.path === MODEL_SYNCS_PATH)).toHaveLength(1);
    expect(gen.calls.filter((c) => c.path === MODEL_SCRIPT_APPLY_PATH)).toHaveLength(0);
    expect(scriptEditorStore.getSnapshot().syncState).toBe("IN_SYNC");
    expect(scriptEditorStore.getSnapshot().bufferSource).toContain('study.device("auto", precision="double")');

    // Clean unmount before testing user_file
    for (const item of activeMounts.splice(0)) {
      act(() => {
        item.root.unmount();
      });
      item.host.remove();
    }
    scriptEditorStore.resetForSessionChange(null, { resetPreferences: true });

    // 2. Untouched user_file in SCENE_AHEAD_UNPATCHED:
    //    `invokeScriptSyncUnpatched()` must NOT call POST /model/script/apply (would wipe UI edits!)
    const user = createBridgeHarness({
      origin: "user_file",
      patchCommitMode: "unpatchable",
    });
    await waitForCondition(
      () => scriptEditorStore.getSnapshot().hydrated,
      "user_file hydration",
    );
    act(() => {
      user.advanceServerSceneRevision();
    });
    await waitForCondition(
      () => scriptEditorStore.getSnapshot().syncState === "SCENE_AHEAD_UNPATCHED",
      "user_file SCENE_AHEAD_UNPATCHED",
    );

    const userSyncRes = await act(async () => invokeScriptSyncUnpatched());
    expect(userSyncRes.status).toBe("cancelled");
    expect(user.calls.filter((c) => c.path === MODEL_SCRIPT_APPLY_PATH)).toHaveLength(0);
    expect(user.calls.filter((c) => c.path === MODEL_SYNCS_PATH)).toHaveLength(0);
  });

  it("fetches and attaches the Tauri local authoring pin for the local sidecar client, and never fetches or sends it for a remote backend client", async () => {
    const localSecretPin = "deadbeef0123456789abcdef01234567";
    const remoteBearerToken = "remote-session-bearer-token-42";
    const tauriInvokeSpy = vi.fn(async (command: string, _args?: Record<string, unknown>) => {
      if (command === "local_compute_operator_capability") {
        return localSecretPin;
      }
      return null;
    });
    window.__TAURI__ = { core: { invoke: tauriInvokeSpy as never } };

    // 1. Local sidecar client: fetches Tauri pin with its local targetApiBase and sends x-fullmag-authoring-pin.
    const localHarness = createBridgeHarness({
      origin: "generated",
      apiOptions: {
        allowLocalAuthoringPin: true,
        baseUrl: "http://127.0.0.1:8081",
      },
    });
    await waitForCondition(
      () => scriptEditorStore.getSnapshot().hydrated,
      "local script hydration",
    );
    await waitForCondition(
      () =>
        tauriInvokeSpy.mock.calls.some(
          ([cmd]) => cmd === "local_compute_operator_capability",
        ),
      "local Tauri authoring pin fetch",
    );
    expect(tauriInvokeSpy).toHaveBeenCalledWith("local_compute_operator_capability", {
      targetApiBase: "http://127.0.0.1:8081",
    });

    act(() => {
      scriptEditorStore.dispatchBufferEdit("import fullmag as fm\nm.Ms = 910e3\n");
    });
    const localApplyRes = await act(async () => invokeScriptApplyToScene());
    expect(localApplyRes.status).toBe("completed");
    const localApplyCall = localHarness.calls.find(
      (c) => c.path === MODEL_SCRIPT_APPLY_PATH && c.method === "POST",
    );
    expect(localApplyCall?.headers.get(SCRIPT_AUTHORING_PIN_HEADER)).toBe(localSecretPin);

    // Clean unmount before mounting remote backend bridge with the same Tauri provider still active.
    for (const item of activeMounts.splice(0)) {
      act(() => {
        item.root.unmount();
      });
      item.host.remove();
    }
    scriptEditorStore.resetForSessionChange(null, { resetPreferences: true });
    tauriInvokeSpy.mockClear();

    // 2. Remote backend client: NEVER invokes Tauri for the local pin and sends ONLY remote Bearer auth.
    const remoteHarness = createBridgeHarness({
      origin: "generated",
      apiOptions: {
        allowLocalAuthoringPin: false,
        authToken: remoteBearerToken,
        baseUrl: "https://remote-hpc.example.org",
        expectedApiInstance: null,
      },
    });
    await waitForCondition(
      () => scriptEditorStore.getSnapshot().hydrated,
      "remote script hydration",
    );

    act(() => {
      scriptEditorStore.dispatchBufferEdit("import fullmag as fm\nm.Ms = 920e3\n");
    });
    const remoteApplyRes = await act(async () => invokeScriptApplyToScene());
    expect(remoteApplyRes.status).toBe("completed");

    expect(tauriInvokeSpy).not.toHaveBeenCalled();
    const remoteApplyCall = remoteHarness.calls.find(
      (c) => c.path.endsWith(MODEL_SCRIPT_APPLY_PATH) && c.method === "POST",
    );
    expect(remoteApplyCall).toBeDefined();
    expect(remoteApplyCall?.headers.get(SCRIPT_AUTHORING_PIN_HEADER)).toBeNull();
    expect(remoteApplyCall?.headers.get("authorization")).toBe(
      `Bearer ${remoteBearerToken}`,
    );
  });
});
