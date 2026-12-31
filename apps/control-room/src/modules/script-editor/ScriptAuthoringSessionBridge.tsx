"use client";

import { useCallback, useEffect, useRef, useState } from "react";

import {
  MODEL_SCENE_PATH,
  MODEL_SCRIPT_PATH,
  SIMULATION_COMMANDS_PATH,
} from "@/kernel/api/apiPaths";
import type {
  SceneResource,
  ScriptSourceResponse,
  StructuredCommandRequest,
} from "@/kernel/api/apiTypes";
import type {
  BeforeModelMutationContext,
  BeforeModelMutationDecision,
} from "@/kernel/api/ControlRoomApi";
import type {
  AuthoringHistoryPairedRestoreRequest,
  AuthoringHistoryPairedRestoreResponse,
  AuthoringHistoryRestoredScriptEvent,
} from "@/kernel/authoring/AuthoringHistoryController";
import type { PendingForm } from "@/kernel/authoring/PendingFormRegistry";
import { useKernel } from "@/kernel/KernelContext";
import { tauriInvoke } from "@/kernel/persistence/ProjectDocumentController";
import { useSceneResource } from "@/kernel/resources/geometryLifecycleResources";
import { isScriptCursorSelectionKind } from "@/kernel/selection/selectionTypes";
import {
  sessionRequestScopeKey,
  sessionResourceIdentityFromStatus,
} from "@/kernel/resources/sessionResourceIdentity";
import { useResource } from "@/kernel/resources/useResource";
import { useSessionScopedResourceKey } from "@/kernel/resources/useSessionScopedResourceKey";
import { useSessionStatusSelector } from "@/kernel/resources/useSessionStatus";

import {
  DeleteScriptImpactDialog,
  type DeleteImpactPreview,
} from "./DeleteScriptImpactDialog";
import { focusOrOpenScriptEditor } from "./manifest";
import {
  NoDivergenceFenceDialog,
  type NoDivergenceFenceChoice,
  type NoDivergenceFenceEditedLine,
} from "./NoDivergenceFenceDialog";
import { canUseLocalDesktopFs } from "@/kernel/runtime/runtimeContext";
import {
  bindSessionScript,
  buildHydrationPayloadFromResponse,
  clearSessionExecutionConsent,
  errorMessageOf,
  executeApplyScript,
  executeReloadScript,
  executeSaveScript,
  sceneRevisionOf,
} from "./scriptAuthoringBridgeActions";
import {
  computeBufferEditedRanges,
  computeUtf8Sha256Hex,
  deriveProposedTargetPaths,
  describeGuardedMutationAction,
  extractDeleteObjectFromMutation,
  mapDeleteImpactPreviewResource,
  normalizeDslSchemaResource,
  resolveRunLockStatus,
} from "./scriptAuthoringBridgeHelpers";
import {
  ScriptExecuteConsentDialog,
  ScriptUnpatchedComputeDialog,
  type R3ScriptConsentTuple,
} from "./ScriptConflictBanners";
import {
  registerScriptEditorHostActions,
  type ScriptApplyActionInput,
  type ScriptEditorActionResult,
  type ScriptSaveActionInput,
} from "./scriptEditorHostActions";
import { buildScriptCursorSelection } from "./scriptCursorBridge";
import {
  scriptEditorStore,
  useScriptEditorState,
} from "./scriptEditorStore";

const ANALYZE_DEBOUNCE_MS = 100;
const PATCH_SYNC_DEBOUNCE_MS = 120;

interface PendingFencePrompt {
  readonly pendingActionLabel: string;
  readonly editedLineCount: number;
  readonly editedLines: readonly NoDivergenceFenceEditedLine[];
  readonly rebaseSafe: boolean;
  readonly rebaseDisabledReason: string | null;
  readonly conflictSummary: string | null;
  readonly resolve: (decision: BeforeModelMutationDecision) => void;
}

interface PendingConsentPrompt {
  readonly scriptPath: string;
  readonly tuple: R3ScriptConsentTuple;
  readonly triggerReason: string;
  readonly resolve: (approved: boolean) => void;
}

interface PendingDeleteImpactPrompt {
  readonly preview: DeleteImpactPreview;
  readonly resolve: (decision: BeforeModelMutationDecision) => void;
}

interface PendingUnpatchedComputePrompt {
  readonly command: StructuredCommandRequest;
  readonly sessionScopeKey: string | null;
}

interface LastHydratedScriptSnapshot {
  readonly sessionId: string;
  readonly data: ScriptSourceResponse;
  readonly scriptRevision: number;
  readonly scriptBindingId: string;
  readonly bindingRevision: number;
  readonly diskDrift: boolean;
  readonly diskSha256: string | null;
}

/**
 * Persistent workspace-level bridge for Python Script Authoring (ADR 0091).
 *
 * Mounted in `ActiveWorkspaceShell` so it survives `Script <-> 3D` tab switches
 * (ADR 0070): hydrates `dsl_schema.v1` + `GET /model/script`, registers the
 * persistent `"scriptBuffer"` `PendingFormRegistry` owner (Review Focus #3),
 * installs the central `ControlRoomApi` No-Divergence Fence & Delete Impact
 * guard, connects paired Undo/Redo (`/script/restore`), debounces non-executing
 * `/script/analyze` (~100ms), auto-syncs `IN_SYNC` UI edits via `/script/patch`,
 * and wires R3 consent `/script/apply`, R2 `/script/save`, `DISK_CONFLICT`, and
 * `409 script_scene_unpatched_conflict` Compute resolution.
 */
export function ScriptAuthoringSessionBridge() {
  const kernel = useKernel();

  const sessionId = useSessionStatusSelector(
    (status) => status.data?.session.session_id ?? null,
  );
  const sessionScopeKey = useSessionStatusSelector((status) =>
    sessionRequestScopeKey(sessionResourceIdentityFromStatus(status.data)),
  );
  const solverState = useSessionStatusSelector(
    (status) => status.data?.solver?.state ?? null,
  );
  const lifecycleSolverState = useSessionStatusSelector(
    (status) => status.data?.lifecycle?.solver ?? null,
  );

  const hydrated = useScriptEditorState((s) => s.hydrated);
  const origin = useScriptEditorState((s) => s.origin);
  const bufferSource = useScriptEditorState((s) => s.bufferSource);
  const appliedSource = useScriptEditorState((s) => s.appliedSource);
  const bufferRevision = useScriptEditorState((s) => s.bufferRevision);
  const cursorByteOffset = useScriptEditorState((s) => s.cursorByteOffset);
  const syncState = useScriptEditorState((s) => s.syncState);
  const runLocked = useScriptEditorState((s) => s.runLocked);
  const runLockedReason = useScriptEditorState((s) => s.runLockedReason);
  const hasSyntaxErrors = useScriptEditorState(
    (s) => s.analysis?.has_syntax_errors ?? false,
  );
  const unpatchedItems = useScriptEditorState((s) => s.unpatchedItems);

  const [isApplying, setIsApplying] = useState(false);
  const [fencePrompt, setFencePrompt] = useState<PendingFencePrompt | null>(null);
  const [fenceBusyChoice, setFenceBusyChoice] = useState<
    Exclude<NoDivergenceFenceChoice, "cancel"> | null
  >(null);
  const [fenceError, setFenceError] = useState<string | null>(null);
  const [consentPrompt, setConsentPrompt] = useState<PendingConsentPrompt | null>(null);
  const [deleteImpactPrompt, setDeleteImpactPrompt] =
    useState<PendingDeleteImpactPrompt | null>(null);
  const [unpatchedComputePrompt, setUnpatchedComputePrompt] =
    useState<PendingUnpatchedComputePrompt | null>(null);
  const [unpatchedComputeBusy, setUnpatchedComputeBusy] = useState<
    "sync" | "fallback" | null
  >(null);
  const [unpatchedComputeError, setUnpatchedComputeError] = useState<string | null>(
    null,
  );

  const [pendingFormOwner] = useState<symbol>(() => Symbol("scriptBuffer"));
  const lastSessionIdRef = useRef<string | null>(null);
  const authoringPinRef = useRef<string | null>(null);
  const bindingRef = useRef<{ scope: string; busy: boolean; unverified: boolean } | null>(null);
  const consentedExactKeysRef = useRef<Set<string>>(new Set());
  const consentedBindingKeysRef = useRef<Set<string>>(new Set());
  const lastHydratedScriptRef = useRef<LastHydratedScriptSnapshot | null>(null);
  const lastSyncedSceneRevRef = useRef<number | null>(null);
  const pendingRebaseAfterSceneRevRef = useRef<number | null>(null);
  const isApplyingOrRestoringRef = useRef(false);
  const isApplyingRef = useRef(false);
  const inPendingFormTransitionApplyRef = useRef(false);
  const lastSyncedPendingFormRef = useRef<{
    readonly dirty: boolean;
    readonly applying: boolean;
    readonly valid: boolean;
    readonly lockReason: string | undefined;
    readonly sessionKey: string | undefined;
  } | null>(null);
  const liveSceneRef = useRef<SceneResource | null>(null);
  const liveSceneRevisionRef = useRef<number | null>(null);
  const sessionScopeKeyRef = useRef<string | null>(sessionScopeKey);
  const sessionIdRef = useRef<string | null>(sessionId);
  const activeFenceResolveRef = useRef<((d: BeforeModelMutationDecision) => void) | null>(null);
  const activeConsentResolveRef = useRef<((approved: boolean) => void) | null>(null);
  const activeDeleteResolveRef = useRef<((d: BeforeModelMutationDecision) => void) | null>(null);

  useEffect(() => {
    sessionScopeKeyRef.current = sessionScopeKey;
    sessionIdRef.current = sessionId;
  }, [sessionId, sessionScopeKey]);

  useEffect(() => {
    return () => {
      activeFenceResolveRef.current?.("abort");
      activeFenceResolveRef.current = null;
      activeConsentResolveRef.current?.(false);
      activeConsentResolveRef.current = null;
      activeDeleteResolveRef.current?.("abort");
      activeDeleteResolveRef.current = null;
    };
  }, []);

  const hasGetScript = typeof kernel.api?.model?.getScript === "function";
  const hasSceneApi = typeof kernel.api?.model?.scene === "function";
  const liveScene = useSceneResource({ enabled: Boolean(sessionId) && hasSceneApi });
  const liveSceneData = liveScene.data;
  const liveSceneRevision = sceneRevisionOf(liveSceneData);

  useEffect(() => {
    liveSceneRef.current = liveSceneData ?? null;
    liveSceneRevisionRef.current = liveSceneRevision;
  }, [liveSceneData, liveSceneRevision]);

  // 1. Optional desktop/Tauri authoring capability pin (only for the local sidecar API client).
  useEffect(() => {
    const allowed =
      typeof kernel.api?.isLocalAuthoringPinAllowed === "function"
        ? kernel.api.isLocalAuthoringPinAllowed()
        : true;
    if (!allowed) {
      authoringPinRef.current = null;
      return;
    }
    const invoke = tauriInvoke();
    if (!invoke) {
      authoringPinRef.current = null;
      return;
    }
    let cancelled = false;
    const targetApiBase =
      typeof kernel.api?.getBaseUrl === "function"
        ? kernel.api.getBaseUrl()
        : undefined;
    const invokePromise = targetApiBase
      ? invoke<unknown>("local_compute_operator_capability", { targetApiBase })
      : invoke<unknown>("local_compute_operator_capability");
    void invokePromise
      .then((value) => {
        if (cancelled) return;
        authoringPinRef.current =
          typeof value === "string" && value.trim().length > 0
            ? value.trim()
            : null;
      })
      .catch(() => {
        if (!cancelled) authoringPinRef.current = null;
      });
    return () => {
      cancelled = true;
      authoringPinRef.current = null;
    };
  }, [kernel.api]);

  // 2. Hydrate single-source `dsl_schema.v1` catalog (ETag cached).
  useEffect(() => {
    if (typeof kernel.api?.platform?.dslSchema !== "function") return;
    const controller = new AbortController();
    void kernel.api.platform
      .dslSchema({ signal: controller.signal })
      .then((schema) => {
        if (controller.signal.aborted || !schema) return;
        scriptEditorStore.setDslSchema(normalizeDslSchemaResource(schema));
      })
      .catch(() => {
        // Non-fatal: editor works without autocomplete schema until next session.
      });
    return () => {
      controller.abort();
    };
  }, [kernel.api]);

  // 3. Reset store & consent memory on session switch.
  useEffect(() => {
    if (lastSessionIdRef.current === sessionId) return;
    const prev = lastSessionIdRef.current;
    lastSessionIdRef.current = sessionId;
    if (prev !== null || sessionId !== null) {
      clearSessionExecutionConsent(
        consentedExactKeysRef.current,
        consentedBindingKeysRef.current,
      );
      lastHydratedScriptRef.current = null;
      lastSyncedSceneRevRef.current = null;
      pendingRebaseAfterSceneRevRef.current = null;
      if (sessionId !== null) {
        scriptEditorStore.resetForSessionChange(sessionId);
      }
    }
  }, [sessionId]);

  // 4. Sync orthogonal `runLocked` flag from live session status (solver + lifecycle).
  useEffect(() => {
    const { locked, reason } = resolveRunLockStatus(
      solverState,
      lifecycleSolverState,
    );
    scriptEditorStore.setRunLocked(locked, reason);
  }, [solverState, lifecycleSolverState]);

  // 5. Resource-driven script source hydration (`GET /v2/sessions/current/model/script`).
  const { resourceKey: scriptResourceKey, sessionIdentity: scriptSessionIdentity } =
    useSessionScopedResourceKey(MODEL_SCRIPT_PATH);
  const loadScriptSource = useCallback(
    ({
      signal,
      sessionScopeKey: scope,
    }: {
      signal: AbortSignal;
      sessionScopeKey?: string;
    }) => kernel.api.model.getScript({ signal, sessionScopeKey: scope }),
    [kernel.api],
  );
  const resolveScriptRevision = useCallback(
    (data: ScriptSourceResponse) => data.script_revision ?? null,
    [],
  );
  const scriptResource = useResource<ScriptSourceResponse>({
    enabled: Boolean(sessionId) && scriptSessionIdentity !== null && hasGetScript,
    load: loadScriptSource,
    notifyOnError: false,
    resolveRevision: resolveScriptRevision,
    resourceKey: scriptResourceKey,
    revisionKey: MODEL_SCRIPT_PATH,
  });
  const refetchScript = scriptResource.refetch;
  const scriptData = scriptResource.data;

  useEffect(() => {
    if (!scriptData || !sessionId) return;
    const prevHydrated = lastHydratedScriptRef.current;
    if (
      prevHydrated &&
      prevHydrated.sessionId === sessionId &&
      prevHydrated.data === scriptData
    ) {
      return;
    }

    const storeSnap = scriptEditorStore.getSnapshot();
    const incomingScriptRev = scriptData.script_revision ?? 0;
    const incomingBindingId = scriptData.script_binding_id ?? "";
    const incomingBindingRev = scriptData.binding_revision ?? 0;
    const incomingDiskDrift = Boolean(scriptData.disk_drift);
    const incomingDiskSha256 = scriptData.disk_sha256 ?? null;

    const sameSession = storeSnap.hydrated && storeSnap.sessionId === sessionId;
    const bindingChanged =
      sameSession &&
      (storeSnap.scriptBindingId !== incomingBindingId ||
        storeSnap.bindingRevision !== incomingBindingRev);

    const hasNewDiskDriftSignal =
      incomingDiskDrift &&
      (!prevHydrated ||
        prevHydrated.sessionId !== sessionId ||
        !prevHydrated.diskDrift ||
        prevHydrated.diskSha256 !== incomingDiskSha256 ||
        (storeSnap.diskConflict &&
          typeof scriptData.disk_source === "string" &&
          storeSnap.diskSource !== scriptData.disk_source));

    const isStaleRevision =
      sameSession &&
      !bindingChanged &&
      incomingScriptRev < storeSnap.scriptRevision &&
      !hasNewDiskDriftSignal;
    const isDuplicateRevision =
      prevHydrated !== null &&
      prevHydrated.sessionId === sessionId &&
      !bindingChanged &&
      incomingScriptRev === prevHydrated.scriptRevision &&
      incomingBindingId === prevHydrated.scriptBindingId &&
      incomingBindingRev === prevHydrated.bindingRevision &&
      !hasNewDiskDriftSignal;

    if (sameSession && incomingBindingRev < storeSnap.bindingRevision) return;
    if (isStaleRevision || isDuplicateRevision) {
      return;
    }

    if (incomingDiskDrift || bindingChanged) {
      clearSessionExecutionConsent(
        consentedExactKeysRef.current,
        consentedBindingKeysRef.current,
      );
    }

    lastHydratedScriptRef.current = {
      sessionId,
      data: scriptData,
      scriptRevision: incomingScriptRev,
      scriptBindingId: incomingBindingId,
      bindingRevision: incomingBindingRev,
      diskDrift: incomingDiskDrift,
      diskSha256: incomingDiskSha256,
    };

    // Never regress local surgical patches or locally rebased scene revision
    // when disk_drift arrives on the same or older script_revision.
    if (
      sameSession &&
      !bindingChanged &&
      incomingScriptRev <= storeSnap.scriptRevision &&
      incomingDiskDrift
    ) {
      scriptEditorStore.markDiskConflict({
        diskSha256: incomingDiskSha256 ?? storeSnap.diskSha256,
        diskSource: scriptData.disk_source ?? null,
      });
      return;
    }

    scriptEditorStore.hydrateFromServer(
      buildHydrationPayloadFromResponse(scriptData, {
        sessionId,
        preserveDirtyBufferAcrossRebind: bindingChanged,
        liveSceneRevision: liveSceneRevisionRef.current,
      }),
    );

    if (
      sameSession &&
      incomingScriptRev > storeSnap.scriptRevision &&
      scriptData.scene_revision === storeSnap.appliedSceneRevision
    ) {
      kernel.authoringHistory?.syncScriptRevision(incomingScriptRev);
    }
  }, [scriptData, sessionId, kernel.authoringHistory]);

  // 6. Listen to thin WS `script:disk-changed` notifications (zero script body in WS).
  useEffect(() => {
    if (typeof kernel.bus?.on !== "function") return;
    const unsubscribe = kernel.bus.on("script:disk-changed", () => {
      clearSessionExecutionConsent(
        consentedExactKeysRef.current,
        consentedBindingKeysRef.current,
      );
      const current = scriptEditorStore.getSnapshot();
      scriptEditorStore.markDiskConflict({ diskSha256: current.diskSha256 });
      refetchScript();
    });
    return () => {
      unsubscribe();
    };
  }, [kernel.bus, refetchScript]);

  // 7. Debounced (~100ms) non-executing CST `/script/analyze`.
  useEffect(() => {
    if (!hydrated || typeof kernel.api?.model?.analyzeScript !== "function") {
      return;
    }
    const capturedRevision = bufferRevision;
    const capturedSource = bufferSource;
    const capturedCursor = cursorByteOffset;
    const controller = new AbortController();

    const timer = setTimeout(() => {
      void kernel.api.model
        .analyzeScript(
          { source: capturedSource, cursor_byte: capturedCursor },
          {
            signal: controller.signal,
            sessionScopeKey: sessionScopeKeyRef.current ?? undefined,
          },
        )
        .then((response) => {
          if (controller.signal.aborted) return;
          if (scriptEditorStore.getSnapshot().bufferRevision !== capturedRevision) {
            return;
          }
          scriptEditorStore.setAnalysis(response.analysis, {
            bufferRevision: capturedRevision,
          });
          // Sync authoritative CST CursorContext into SelectionController whenever
          // the user is actively inspecting a script cursor target so the inspector
          // never stays one-click behind `/analyze`.
          const latestSnap = scriptEditorStore.getSnapshot();
          const currentSel = kernel.selection?.get?.();
          if (
            currentSel &&
            isScriptCursorSelectionKind(currentSel.kind) &&
            latestSnap.cursorByteOffset === capturedCursor
          ) {
            kernel.selection.set(
              buildScriptCursorSelection(latestSnap, capturedCursor),
              "script-editor",
            );
          }
        })
        .catch(() => {
          // Aborted or transient failure; next edit re-analyzes cleanly.
        });
    }, ANALYZE_DEBOUNCE_MS);

    return () => {
      clearTimeout(timer);
      controller.abort();
    };
  }, [hydrated, bufferSource, bufferRevision, cursorByteOffset, kernel.api, kernel.selection]);

  // 8. Auto-sync surgical `/patch` when SceneDocument advances in IN_SYNC
  //    (or right after an approved Disjoint-Span Rebase).
  useEffect(() => {
    if (
      liveSceneRevision === null ||
      typeof kernel.api?.model?.patchScript !== "function"
    ) {
      return;
    }
    scriptEditorStore.noteLiveSceneRevision(liveSceneRevision);

    const snap = scriptEditorStore.getSnapshot();
    if (
      !snap.hydrated ||
      snap.appliedSceneRevision === null ||
      liveSceneRevision <= snap.appliedSceneRevision ||
      lastSyncedSceneRevRef.current === liveSceneRevision ||
      isApplyingOrRestoringRef.current
    ) {
      return;
    }

    const approvedRebase =
      pendingRebaseAfterSceneRevRef.current !== null &&
      liveSceneRevision > pendingRebaseAfterSceneRevRef.current;
    const cleanBuffer = snap.bufferSource === snap.appliedSource;
    const cleanInSync =
      cleanBuffer &&
      (!snap.unpatchedSceneDrift ||
        snap.origin === "generated" ||
        snap.origin === "none");
    // Only commit surgical patches when the server owns an active S2_applied
    // snapshot (`scriptRevision > 0`). Read-only disk scripts (`scriptRevision === 0`)
    // have no server-owned S2_applied yet, so `commit: true` always returns 409.
    const shouldCommit = cleanInSync && snap.scriptRevision > 0;
    if (!shouldCommit && !approvedRebase) {
      return;
    }

    const controller = new AbortController();
    const timer = setTimeout(() => {
      if (controller.signal.aborted) return;
      const latestSnap = scriptEditorStore.getSnapshot();
      if (
        !latestSnap.hydrated ||
        latestSnap.appliedSceneRevision === null ||
        liveSceneRevision <= latestSnap.appliedSceneRevision ||
        lastSyncedSceneRevRef.current === liveSceneRevision ||
        isApplyingOrRestoringRef.current
      ) {
        return;
      }
      const latestApprovedRebase =
        pendingRebaseAfterSceneRevRef.current !== null &&
        liveSceneRevision > pendingRebaseAfterSceneRevRef.current;
      const latestCleanBuffer = latestSnap.bufferSource === latestSnap.appliedSource;
      const latestCleanInSync =
        latestCleanBuffer &&
        (!latestSnap.unpatchedSceneDrift ||
          latestSnap.origin === "generated" ||
          latestSnap.origin === "none");
      const latestShouldCommit = latestCleanInSync && latestSnap.scriptRevision > 0;
      if (!latestShouldCommit && !latestApprovedRebase) {
        return;
      }

      lastSyncedSceneRevRef.current = liveSceneRevision;
      pendingRebaseAfterSceneRevRef.current = null;
      const expectedBufferRevision = latestSnap.bufferRevision;
      const sourceToPatch = latestShouldCommit
        ? latestSnap.appliedSource
        : latestSnap.bufferSource;

      void kernel.api.model
        .patchScript(
          {
            mode: "preview",
            ...(latestShouldCommit ? { commit: true } : {}),
            source: sourceToPatch,
            base_scene_revision: latestSnap.appliedSceneRevision,
            target_scene_revision: liveSceneRevision,
          },
          {
            signal: controller.signal,
            sessionScopeKey: sessionScopeKeyRef.current ?? undefined,
          },
        )
        .then(async (response) => {
          if (controller.signal.aborted) return;
          const unpatchable = response.result.unpatchable ?? [];
          if (latestApprovedRebase && !latestCleanInSync) {
            if (unpatchable.length > 0) {
              scriptEditorStore.markUnpatchedSceneDrift(unpatchable);
              return;
            }
            if (
              scriptEditorStore.getSnapshot().bufferRevision !== expectedBufferRevision
            ) {
              return;
            }
            scriptEditorStore.applyRebasedBufferPatch({
              expectedBufferRevision,
              edits: response.result.edits,
              rebasedSceneRevision: liveSceneRevision,
            });
            return;
          }

          // Clean IN_SYNC auto-sync (`commit: true`): never claim IN_SYNC unless
          // the backend persisted S2_applied (`response.committed === true`) cleanly.
          if (
            response.unpatched_scene_drift === true ||
            unpatchable.length > 0 ||
            response.committed !== true
          ) {
            scriptEditorStore.markUnpatchedSceneDrift(
              unpatchable,
              response.script_revision,
            );
            if (
              typeof response.script_revision === "number" &&
              Number.isFinite(response.script_revision)
            ) {
              kernel.authoringHistory?.syncScriptRevision(response.script_revision);
            }
            return;
          }
          if (
            scriptEditorStore.getSnapshot().bufferRevision !== expectedBufferRevision
          ) {
            if (
              typeof response.script_revision === "number" &&
              Number.isFinite(response.script_revision)
            ) {
              kernel.authoringHistory?.syncScriptRevision(response.script_revision);
            }
            refetchScript();
            return;
          }
          const nextSha =
            response.patched_source_sha256 ??
            (response.result.edits.length === 0 && response.source_sha256
              ? response.source_sha256
              : await computeUtf8Sha256Hex(
                  response.result.patched_source ?? sourceToPatch,
                ));
          if (controller.signal.aborted) return;
          if (
            scriptEditorStore.getSnapshot().bufferRevision !== expectedBufferRevision
          ) {
            if (
              typeof response.script_revision === "number" &&
              Number.isFinite(response.script_revision)
            ) {
              kernel.authoringHistory?.syncScriptRevision(response.script_revision);
            }
            refetchScript();
            return;
          }
          const patchResult = scriptEditorStore.applySurgicalPatchFromServer({
            edits: response.result.edits,
            expectedBufferRevision,
            newAppliedSourceSha256: nextSha,
            newScriptRevision: response.script_revision,
            newSceneRevision: liveSceneRevision,
            unsavedToDisk:
              response.result.edits.length > 0
                ? true
                : scriptEditorStore.getSnapshot().unsavedToDisk,
          });
          if (patchResult) {
            kernel.authoringHistory?.attachCommittedScriptForSceneRevision({
              sceneRevision: liveSceneRevision,
              scriptAfter: patchResult.text,
              scriptAfterSha256: nextSha,
              scriptRevision: response.script_revision,
            });
          }
          kernel.authoringHistory?.syncScriptRevision(response.script_revision);
        })
        .catch((error: unknown) => {
          if (!controller.signal.aborted) {
            if (lastSyncedSceneRevRef.current === liveSceneRevision) {
              lastSyncedSceneRevRef.current = null;
            }
            const status =
              error && typeof error === "object" && "status" in error
                ? (error as { status?: unknown }).status
                : null;
            if (status === 409) {
              refetchScript();
            }
          }
        });
    }, PATCH_SYNC_DEBOUNCE_MS);

    return () => {
      clearTimeout(timer);
      controller.abort();
    };
  }, [liveSceneRevision, kernel.api, kernel.authoringHistory, refetchScript]);

  // 9. API-backed host action callbacks.
  const requestR3Consent = useCallback(
    (
      scriptPath: string,
      tuple: R3ScriptConsentTuple,
      triggerReason: string,
    ): Promise<boolean> =>
      new Promise<boolean>((resolve) => {
        activeConsentResolveRef.current?.(false);
        let settled = false;
        const wrappedResolve = (approved: boolean) => {
          if (settled) return;
          settled = true;
          if (activeConsentResolveRef.current === wrappedResolve) {
            activeConsentResolveRef.current = null;
          }
          resolve(approved);
        };
        activeConsentResolveRef.current = wrappedResolve;
        setConsentPrompt({
          scriptPath,
          tuple,
          triggerReason,
          resolve: wrappedResolve,
        });
      }),
    [],
  );

  const applyToScene = useCallback(
    (input?: ScriptApplyActionInput): Promise<ScriptEditorActionResult> => {
      if (bindingRef.current?.scope === sessionScopeKeyRef.current) {
        return Promise.resolve({
          status: "failed",
          message: "Verify the session script with Bind script before applying it.",
        });
      }
      const localPinAllowed =
        typeof kernel.api?.isLocalAuthoringPinAllowed === "function"
          ? kernel.api.isLocalAuthoringPinAllowed()
          : true;
      return executeApplyScript(input, {
        api: kernel.api,
        resources: kernel.resources,
        authoringHistory: kernel.authoringHistory,
        sessionId: sessionIdRef.current,
        sessionScopeKey: sessionScopeKeyRef.current,
        authoringPin: localPinAllowed ? authoringPinRef.current : null,
        beforeScene: liveSceneRef.current,
        consentedExactKeys: consentedExactKeysRef.current,
        consentedBindingKeys: consentedBindingKeysRef.current,
        requestR3Consent,
        onAppliedSceneRevision: (rev) => {
          lastSyncedSceneRevRef.current = rev;
        },
        setApplyingState: (applying) => {
          isApplyingOrRestoringRef.current = applying;
          isApplyingRef.current = applying;
          setIsApplying(applying);
        },
      });
    },
    [kernel.api, kernel.authoringHistory, kernel.resources, requestR3Consent],
  );

  const applyToSceneRef = useRef(applyToScene);
  useEffect(() => {
    applyToSceneRef.current = applyToScene;
  }, [applyToScene]);

  const saveToDisk = useCallback(
    (input: ScriptSaveActionInput): Promise<ScriptEditorActionResult> => {
      // A server-side bind changes the save target before the file has been reviewed.
      if (input.target === "session_script" && bindingRef.current?.scope === sessionScopeKeyRef.current) {
        return Promise.resolve({
          status: "failed",
          message: "Verify the session script with Bind script before saving. You can export a copy.",
        });
      }
      const localPinAllowed =
        typeof kernel.api?.isLocalAuthoringPinAllowed === "function"
          ? kernel.api.isLocalAuthoringPinAllowed()
          : true;
      const runtimeSnapshot = kernel.runtimeContext?.getSnapshot();
      const allowDesktopFs = runtimeSnapshot
        ? canUseLocalDesktopFs(runtimeSnapshot)
        : undefined;
      return executeSaveScript(input, {
        api: kernel.api,
        resources: kernel.resources,
        authoringHistory: kernel.authoringHistory,
        sessionId: sessionIdRef.current,
        sessionScopeKey: sessionScopeKeyRef.current,
        authoringPin: localPinAllowed ? authoringPinRef.current : null,
        liveScene: liveSceneRef.current,
        consentedExactKeys: consentedExactKeysRef.current,
        consentedBindingKeys: consentedBindingKeysRef.current,
        refetchScript,
        canUseLocalDesktopFs: allowDesktopFs,
        hasServerFileBrowserHost: kernel.hasServerFileBrowserHost,
        requestServerFileBrowser: kernel.requestServerFileBrowser,
      });
    },
    [
      kernel.api,
      kernel.authoringHistory,
      kernel.hasServerFileBrowserHost,
      kernel.requestServerFileBrowser,
      kernel.resources,
      kernel.runtimeContext,
      refetchScript,
    ],
  );

  const reloadFromDisk = useCallback(
    (): Promise<ScriptEditorActionResult> =>
      executeReloadScript({
        api: kernel.api,
        sessionId: sessionIdRef.current,
        sessionScopeKey: sessionScopeKeyRef.current,
        liveScene: liveSceneRef.current,
        consentedExactKeys: consentedExactKeysRef.current,
        consentedBindingKeys: consentedBindingKeysRef.current,
      }),
    [kernel.api],
  );

  const keepBuffer = useCallback(async (): Promise<ScriptEditorActionResult> => {
    const snap = scriptEditorStore.getSnapshot();
    scriptEditorStore.resolveDiskConflict({
      action: "keep_buffer",
      diskSha256: snap.diskSha256,
      diskSource: snap.diskSource,
    });
    return { status: "completed", message: "Kept current editor buffer." };
  }, []);

  const reviewUnpatchedInScript = useCallback(() => {
    focusOrOpenScriptEditor(kernel.layout);
    const first = scriptEditorStore.getSnapshot().unpatchedItems[0];
    if (first?.span) {
      scriptEditorStore.requestJumpToLocation({
        byteStart: first.span.start,
        byteEnd: first.span.end,
        line: first.line ?? undefined,
        focusEditor: true,
        source: "inspector",
      });
    }
  }, [kernel.layout]);

  const syncUnpatchedScript = useCallback(async (): Promise<ScriptEditorActionResult> => {
    const snap = scriptEditorStore.getSnapshot();
    if (snap.runLocked) {
      return {
        status: "failed",
        message:
          snap.runLockedReason ??
          "Cannot sync script while a simulation run is active.",
      };
    }

    // Only apply the editor buffer back onto SceneDocument when the user has
    // actually edited the script buffer to reconcile the unpatched UI changes.
    if (snap.bufferSource !== snap.appliedSource) {
      return applyToSceneRef.current();
    }

    // For Fullmag-managed generated/scratch scripts whose buffer has no local
    // edits, regenerate the script FROM the current SceneDocument instead of
    // re-applying the stale buffer (which would overwrite the user's UI edits!).
    if (
      snap.origin !== "user_file" &&
      typeof kernel.api?.model?.syncAuthoringScript === "function"
    ) {
      try {
        const expectedRev =
          sceneRevisionOf(liveSceneRef.current) ??
          snap.liveSceneRevision ??
          undefined;
        await kernel.api.model.syncAuthoringScript(
          expectedRev !== undefined
            ? { expected_scene_revision: expectedRev }
            : {},
          sessionScopeKeyRef.current
            ? { sessionScopeKey: sessionScopeKeyRef.current }
            : undefined,
        );
        if (typeof kernel.api?.model?.getScript === "function") {
          const fresh = await kernel.api.model.getScript(
            sessionScopeKeyRef.current
              ? { sessionScopeKey: sessionScopeKeyRef.current }
              : undefined,
          );
          const effectiveLiveRev =
            sceneRevisionOf(liveSceneRef.current) ??
            fresh.scene_revision ??
            snap.liveSceneRevision;
          scriptEditorStore.hydrateFromServer(
            buildHydrationPayloadFromResponse(fresh, {
              sessionId: sessionIdRef.current,
              liveSceneRevision: effectiveLiveRev,
              forceReplaceBuffer: true,
            }),
          );
          if (typeof effectiveLiveRev === "number") {
            lastSyncedSceneRevRef.current = effectiveLiveRev;
          }
          if (
            typeof fresh.script_revision === "number" &&
            Number.isFinite(fresh.script_revision)
          ) {
            kernel.authoringHistory?.syncScriptRevision(fresh.script_revision);
          }
        } else {
          refetchScript();
        }
        return {
          status: "completed",
          message: "Synchronized canonical script from the current scene.",
        };
      } catch (error) {
        return {
          status: "failed",
          message: errorMessageOf(error),
        };
      }
    }

    // Untouched user_file behind the scene: open the editor for manual
    // reconciliation rather than overwriting the scene with stale Python.
    reviewUnpatchedInScript();
    return {
      status: "cancelled",
      message:
        "Edit your script to reflect the UI changes before applying, or choose canonical scene fallback.",
    };
  }, [
    kernel.api,
    kernel.authoringHistory,
    refetchScript,
    reviewUnpatchedInScript,
  ]);

  // 10. Register live host actions.
  useEffect(() => {
    return registerScriptEditorHostActions({
      bindSessionScript: async (entry, id, scope) => {
        const isCurrent = () => sessionScopeKeyRef.current === scope && sessionIdRef.current === id;
        if (!isCurrent() || isApplyingRef.current || bindingRef.current?.busy) {
          return { status: "failed", message: "Wait for the active script and refresh the session files." };
        }
        const attempt = {
          scope,
          busy: true,
          unverified: bindingRef.current?.scope === scope && bindingRef.current.unverified,
        };
        bindingRef.current = attempt;
        try {
          await bindSessionScript(kernel.api, entry, id, scope, authoringPinRef.current, () => {
            attempt.unverified = true;
            if (isCurrent()) {
              clearSessionExecutionConsent(consentedExactKeysRef.current, consentedBindingKeysRef.current);
            }
          }, isCurrent);
          attempt.unverified = false;
          kernel.authoringHistory?.syncScriptRevision(scriptEditorStore.getSnapshot().scriptRevision);
          return { status: "completed" };
        } catch (error) {
          return { status: "failed", message: errorMessageOf(error) };
        } finally {
          attempt.busy = false;
          if (!attempt.unverified) bindingRef.current = null;
        }
      },
      applyToScene,
      saveToDisk,
      reloadFromDisk,
      keepBuffer,
      syncUnpatchedScript,
      reviewUnpatchedInScript,
      requestAnalyze: async (input) => {
        if (typeof kernel.api?.model?.analyzeScript !== "function") return;
        const response = await kernel.api.model.analyzeScript(
          { source: input.source, cursor_byte: input.cursorByteOffset },
          { sessionScopeKey: sessionScopeKeyRef.current ?? undefined },
        );
        if (
          scriptEditorStore.getSnapshot().bufferRevision === input.bufferRevision
        ) {
          scriptEditorStore.setAnalysis(response.analysis, {
            bufferRevision: input.bufferRevision,
          });
        }
      },
    });
  }, [
    applyToScene,
    saveToDisk,
    reloadFromDisk,
    keepBuffer,
    syncUnpatchedScript,
    reviewUnpatchedInScript,
    kernel.api,
    kernel.authoringHistory,
  ]);

  // 11. Register persistent `"scriptBuffer"` owner in `PendingFormRegistry` (Review Focus #3).
  //     Never unregister across state updates or while `isApplying === true` so
  //     `Open Project` / `New Problem` transitions see stable ownership and can
  //     adopt the clean post-Apply state without aborting mid-Apply.
  const buildPendingFormEntry = useCallback(
    (overrides?: { readonly dirty?: boolean; readonly applying?: boolean }): PendingForm => {
      const syncToRegistry = (entry: PendingForm) => {
        const registry = kernel.pendingForms;
        if (!registry) return;
        const prev = lastSyncedPendingFormRef.current;
        if (
          prev &&
          prev.dirty === entry.dirty &&
          prev.applying === entry.applying &&
          prev.valid === entry.valid &&
          prev.lockReason === entry.lockReason &&
          prev.sessionKey === entry.sessionKey
        ) {
          return;
        }
        if (!registry.update(pendingFormOwner, entry)) {
          registry.register(pendingFormOwner, entry);
        }
        lastSyncedPendingFormRef.current = {
          dirty: entry.dirty,
          applying: entry.applying,
          valid: entry.valid,
          lockReason: entry.lockReason,
          sessionKey: entry.sessionKey,
        };
      };

      const makeEntry = (nextOverrides?: {
        readonly dirty?: boolean;
        readonly applying?: boolean;
      }): PendingForm => {
        const snap = scriptEditorStore.getSnapshot();
        const dirty =
          nextOverrides?.dirty ??
          (snap.syncState === "BUFFER_AHEAD" || snap.syncState === "DIVERGED");
        const applying = nextOverrides?.applying ?? isApplyingRef.current;
        return {
          mode: "scriptBuffer",
          dirty,
          applying,
          valid: !(snap.analysis?.has_syntax_errors ?? false),
          lockReason: snap.runLocked
            ? (snap.runLockedReason ?? "Active simulation run locks script apply.")
            : undefined,
          sessionKey: sessionScopeKeyRef.current ?? undefined,
          apply: async () => {
            inPendingFormTransitionApplyRef.current = true;
            try {
              const result = await applyToSceneRef.current();
              const completed = result.status === "completed";
              const postSnap = scriptEditorStore.getSnapshot();
              syncToRegistry(
                makeEntry({
                  dirty:
                    postSnap.syncState === "BUFFER_AHEAD" ||
                    postSnap.syncState === "DIVERGED",
                  applying: false,
                }),
              );
              return completed;
            } finally {
              inPendingFormTransitionApplyRef.current = false;
            }
          },
          reset: () => {
            scriptEditorStore.discardBufferEdits();
          },
        };
      };
      return makeEntry(overrides);
    },
    [kernel.pendingForms, pendingFormOwner],
  );

  useEffect(() => {
    const registry = kernel.pendingForms;
    if (!registry) return;
    return () => {
      lastSyncedPendingFormRef.current = null;
      registry.unregister(pendingFormOwner);
    };
  }, [kernel.pendingForms, pendingFormOwner]);

  useEffect(() => {
    const registry = kernel.pendingForms;
    if (!registry || inPendingFormTransitionApplyRef.current) return;
    if (!hydrated) {
      if (!isApplying) {
        lastSyncedPendingFormRef.current = null;
        registry.unregister(pendingFormOwner);
      }
      return;
    }
    const entry = buildPendingFormEntry({
      dirty: syncState === "BUFFER_AHEAD" || syncState === "DIVERGED",
      applying: isApplying,
    });
    const prev = lastSyncedPendingFormRef.current;
    if (
      prev &&
      prev.dirty === entry.dirty &&
      prev.applying === entry.applying &&
      prev.valid === entry.valid &&
      prev.lockReason === entry.lockReason &&
      prev.sessionKey === entry.sessionKey
    ) {
      return;
    }
    if (!registry.update(pendingFormOwner, entry)) {
      registry.register(pendingFormOwner, entry);
    }
    lastSyncedPendingFormRef.current = {
      dirty: entry.dirty,
      applying: entry.applying,
      valid: entry.valid,
      lockReason: entry.lockReason,
      sessionKey: entry.sessionKey,
    };
  }, [
    kernel.pendingForms,
    pendingFormOwner,
    buildPendingFormEntry,
    hydrated,
    syncState,
    isApplying,
    hasSyntaxErrors,
    runLocked,
    runLockedReason,
    sessionScopeKey,
  ]);

  // 12. Connect `AuthoringHistoryController` atomic paired Undo/Redo (`/script/restore`)
  //     and live `S2_applied` snapshot provider for global UI Inspector mutations.
  useEffect(() => {
    const history = kernel.authoringHistory;
    if (
      !history ||
      typeof history.setPairedSnapshotRestorer !== "function" ||
      typeof kernel.api?.model?.restoreScript !== "function"
    ) {
      return;
    }

    const restorer = async (
      request: AuthoringHistoryPairedRestoreRequest,
      options?: { readonly sessionScopeKey?: string; readonly signal?: AbortSignal },
    ): Promise<AuthoringHistoryPairedRestoreResponse> => {
      const scope = options?.sessionScopeKey ?? sessionScopeKeyRef.current ?? undefined;
      isApplyingOrRestoringRef.current = true;
      try {
        const restored = await kernel.api.model.restoreScript(
          {
            expected_scene_revision: request.expected_scene_revision,
            expected_script_revision:
              request.expected_script_revision ??
              scriptEditorStore.getSnapshot().scriptRevision,
            target_scene_revision: request.target_scene_revision ?? null,
            scene_document: request.scene_document,
            applied_source: request.applied_source,
            applied_source_sha256: request.applied_source_sha256,
          },
          {
            signal: options?.signal,
            sessionScopeKey: scope,
            authoringPin:
              typeof kernel.api?.isLocalAuthoringPinAllowed === "function" &&
              !kernel.api.isLocalAuthoringPinAllowed()
                ? null
                : authoringPinRef.current,
          },
        );
        const committedScene = await kernel.api.model.scene({
          signal: options?.signal,
          sessionScopeKey: scope,
        });
        return {
          committed_scene: committedScene,
          scene_revision: restored.scene_revision,
          script_revision: restored.script_revision,
          applied_source: request.applied_source,
          applied_source_sha256: restored.source_sha256,
        };
      } finally {
        isApplyingOrRestoringRef.current = false;
      }
    };

    const onScriptRestored = (event: AuthoringHistoryRestoredScriptEvent) => {
      lastSyncedSceneRevRef.current = event.sceneRevision;
      scriptEditorStore.markApplied({
        source: event.appliedSource,
        source_sha256: event.appliedSourceSha256,
        script_revision: event.scriptRevision,
        scene_revision: event.sceneRevision,
      });
      kernel.resources.invalidate(MODEL_SCRIPT_PATH, event.scriptRevision);
      kernel.resources.invalidate(MODEL_SCENE_PATH, event.sceneRevision);
    };

    const snapshotProvider = () => {
      const snap = scriptEditorStore.getSnapshot();
      if (!snap.hydrated) return null;
      return {
        appliedSource: snap.appliedSource,
        appliedSourceSha256: snap.appliedSourceSha256,
        sceneRevision: snap.appliedSceneRevision,
        scriptRevision: snap.scriptRevision,
        unpatchedSceneDrift: snap.unpatchedSceneDrift,
      };
    };

    history.setPairedSnapshotRestorer(restorer, onScriptRestored);
    history.setScriptSnapshotProvider?.(snapshotProvider);
    return () => {
      history.setPairedSnapshotRestorer(null, null);
      history.setScriptSnapshotProvider?.(null);
    };
  }, [kernel.authoringHistory, kernel.api, kernel.resources]);

  // 13. Central `ControlRoomApi` No-Divergence Fence + Delete Script Impact guard.
  useEffect(() => {
    if (typeof kernel.api?.registerBeforeModelMutationGuard !== "function") {
      return;
    }
    const unregister = kernel.api.registerBeforeModelMutationGuard(
      async (context: BeforeModelMutationContext): Promise<BeforeModelMutationDecision> => {
        const snap = scriptEditorStore.getSnapshot();
        if (!snap.hydrated) return "proceed";

        // Step A: No-Divergence Fence whenever unapplied script edits exist.
        if (snap.syncState === "BUFFER_AHEAD" || snap.syncState === "DIVERGED") {
          const { editedRanges, editedLines } = computeBufferEditedRanges(
            snap.appliedSource,
            snap.bufferSource,
          );
          let rebaseSafe = false;
          let conflictSummary: string | null = null;
          if (typeof kernel.api.model?.patchScript === "function") {
            try {
              const check = await kernel.api.model.patchScript(
                {
                  mode: "rebase_check",
                  source: snap.bufferSource,
                  base_scene_revision: snap.appliedSceneRevision,
                  edited_ranges: [...editedRanges],
                  proposed_target_paths: deriveProposedTargetPaths(context, {
                    liveScene: liveSceneRef.current,
                    bindings: snap.bindings,
                  }),
                },
                { sessionScopeKey: sessionScopeKeyRef.current ?? undefined },
              );
              rebaseSafe = Boolean(check.result.rebase_safe);
              const conflicts = check.result.rebase_conflicts ?? [];
              if (!rebaseSafe && conflicts.length > 0) {
                conflictSummary = conflicts
                  .map((conflict) => conflict.reason)
                  .filter(Boolean)
                  .join("; ");
              }
            } catch (error) {
              rebaseSafe = false;
              conflictSummary = `Rebase safety check could not be verified: ${errorMessageOf(error)}`;
            }
          }

          const fenceDecision = await new Promise<BeforeModelMutationDecision>(
            (resolve) => {
              activeFenceResolveRef.current?.("abort");
              let settled = false;
              const wrappedResolve = (decision: BeforeModelMutationDecision) => {
                if (settled) return;
                settled = true;
                if (activeFenceResolveRef.current === wrappedResolve) {
                  activeFenceResolveRef.current = null;
                }
                resolve(decision);
              };
              activeFenceResolveRef.current = wrappedResolve;
              setFenceError(null);
              setFenceBusyChoice(null);
              setFencePrompt({
                pendingActionLabel: describeGuardedMutationAction(context),
                editedLineCount: editedLines.length,
                editedLines,
                rebaseSafe,
                rebaseDisabledReason: rebaseSafe
                  ? null
                  : (conflictSummary ??
                    "Disjoint-Span Rebase is disabled because the pending UI edit overlaps unapplied script lines."),
                conflictSummary,
                resolve: wrappedResolve,
              });
            },
          );
          if (fenceDecision === "abort") {
            return "abort";
          }
        }

        // Step B: 10-surface Delete Script Impact Preview before deleting an object.
        const deleteObjectId = extractDeleteObjectFromMutation(context);
        const latestSnap = scriptEditorStore.getSnapshot();
        if (
          deleteObjectId &&
          latestSnap.hydrated &&
          latestSnap.bufferSource.trim().length > 0 &&
          typeof kernel.api.model?.patchScript === "function"
        ) {
          try {
            const previewResp = await kernel.api.model.patchScript(
              {
                mode: "preview",
                source: latestSnap.bufferSource,
                delete_entity_preview: { entity_id: deleteObjectId },
              },
              { sessionScopeKey: sessionScopeKeyRef.current ?? undefined },
            );
            const rawPreview = previewResp.result.delete_preview;
            if (
              rawPreview &&
              (rawPreview.references.length > 0 ||
                !rawPreview.safe_to_delete_without_cascade)
            ) {
              const targetObj = liveSceneRef.current?.objects?.find(
                (obj) => obj.id === deleteObjectId,
              );
              const entityLabel =
                (typeof targetObj?.name === "string" && targetObj.name.trim()) ||
                deleteObjectId;
              const mapped = mapDeleteImpactPreviewResource(rawPreview, entityLabel);
              return await new Promise<BeforeModelMutationDecision>((resolve) => {
                activeDeleteResolveRef.current?.("abort");
                let settled = false;
                const wrappedResolve = (decision: BeforeModelMutationDecision) => {
                  if (settled) return;
                  settled = true;
                  if (activeDeleteResolveRef.current === wrappedResolve) {
                    activeDeleteResolveRef.current = null;
                  }
                  resolve(decision);
                };
                activeDeleteResolveRef.current = wrappedResolve;
                setDeleteImpactPrompt({ preview: mapped, resolve: wrappedResolve });
              });
            }
          } catch {
            // Fall through to standard delete flow when preview cannot be computed.
          }
        }

        return "proceed";
      },
    );
    return () => {
      unregister();
    };
  }, [kernel.api]);

  // 14. Listen for 409 `script_scene_unpatched_conflict` on Compute dispatch.
  useEffect(() => {
    if (typeof kernel.bus?.on !== "function") return;
    const unsubscribe = kernel.bus.on("script:unpatched-compute-conflict", (event) => {
      setUnpatchedComputeBusy(null);
      setUnpatchedComputeError(null);
      setUnpatchedComputePrompt({
        command: event.command,
        sessionScopeKey: event.sessionScopeKey,
      });
    });
    return () => {
      unsubscribe();
    };
  }, [kernel.bus]);

  const handleFenceChoice = useCallback(
    async (choice: NoDivergenceFenceChoice) => {
      if (!fencePrompt) return;
      const currentPrompt = fencePrompt;
      const closeCurrentPrompt = () => {
        setFencePrompt((prev) => (prev === currentPrompt ? null : prev));
        setFenceBusyChoice(null);
        setFenceError(null);
      };
      if (choice === "cancel") {
        closeCurrentPrompt();
        currentPrompt.resolve("abort");
        return;
      }
      if (choice === "discard_script_edits") {
        setFenceBusyChoice("discard_script_edits");
        scriptEditorStore.discardBufferEdits();
        closeCurrentPrompt();
        currentPrompt.resolve("proceed");
        return;
      }
      if (choice === "disjoint_span_rebase") {
        if (!currentPrompt.rebaseSafe) return;
        const snap = scriptEditorStore.getSnapshot();
        pendingRebaseAfterSceneRevRef.current =
          snap.liveSceneRevision ?? snap.appliedSceneRevision ?? 0;
        closeCurrentPrompt();
        currentPrompt.resolve("proceed");
        return;
      }
      if (choice === "apply_script_first") {
        setFenceBusyChoice("apply_script_first");
        setFenceError(null);
        const result = await applyToSceneRef.current();
        if (result.status === "completed") {
          closeCurrentPrompt();
          currentPrompt.resolve("proceed");
          return;
        }
        setFenceBusyChoice(null);
        setFenceError(
          result.message ?? "Applying script edits did not complete.",
        );
      }
    },
    [fencePrompt],
  );

  const handleConsentApprove = useCallback(() => {
    if (!consentPrompt) return;
    const current = consentPrompt;
    setConsentPrompt((prev) => (prev === current ? null : prev));
    current.resolve(true);
  }, [consentPrompt]);

  const handleConsentCancel = useCallback(() => {
    if (!consentPrompt) return;
    const current = consentPrompt;
    setConsentPrompt((prev) => (prev === current ? null : prev));
    current.resolve(false);
  }, [consentPrompt]);

  const handleDeleteImpactConfirm = useCallback(() => {
    if (!deleteImpactPrompt) return;
    const current = deleteImpactPrompt;
    setDeleteImpactPrompt((prev) => (prev === current ? null : prev));
    current.resolve("proceed");
  }, [deleteImpactPrompt]);

  const handleDeleteImpactKeepManual = useCallback(
    (preview: DeleteImpactPreview) => {
      if (!deleteImpactPrompt) return;
      const current = deleteImpactPrompt;
      setDeleteImpactPrompt((prev) => (prev === current ? null : prev));
      focusOrOpenScriptEditor(kernel.layout);
      if (preview.primaryLine) {
        scriptEditorStore.requestJumpToLocation({
          byteStart: 0,
          line: preview.primaryLine,
          focusEditor: true,
          source: "inspector",
        });
      }
      current.resolve("abort");
    },
    [deleteImpactPrompt, kernel.layout],
  );

  const handleDeleteImpactCancel = useCallback(() => {
    if (!deleteImpactPrompt) return;
    const current = deleteImpactPrompt;
    setDeleteImpactPrompt((prev) => (prev === current ? null : prev));
    current.resolve("abort");
  }, [deleteImpactPrompt]);

  const handleUnpatchedComputeSync = useCallback(async () => {
    setUnpatchedComputeBusy("sync");
    setUnpatchedComputeError(null);
    try {
      const result = await syncUnpatchedScript();
      if (result.status === "completed") {
        setUnpatchedComputePrompt(null);
        setUnpatchedComputeError(null);
        return;
      }
      if (result.status === "cancelled") {
        setUnpatchedComputePrompt(null);
        setUnpatchedComputeError(null);
        return;
      }
      if (result.status === "failed") {
        setUnpatchedComputeError(
          result.message ?? "Synchronizing script did not complete.",
        );
      }
    } catch (error) {
      setUnpatchedComputeError(errorMessageOf(error));
    } finally {
      setUnpatchedComputeBusy(null);
    }
  }, [syncUnpatchedScript]);

  const handleUnpatchedComputeFallback = useCallback(async () => {
    if (!unpatchedComputePrompt) return;
    setUnpatchedComputeBusy("fallback");
    setUnpatchedComputeError(null);
    try {
      const commandWithFallback: StructuredCommandRequest = {
        ...unpatchedComputePrompt.command,
        allow_canonical_scene_fallback: true,
      };
      await kernel.api.commands.submit(
        commandWithFallback,
        unpatchedComputePrompt.sessionScopeKey
          ? { sessionScopeKey: unpatchedComputePrompt.sessionScopeKey }
          : undefined,
      );
      kernel.resources.invalidate(SIMULATION_COMMANDS_PATH, Date.now());
      setUnpatchedComputePrompt(null);
      setUnpatchedComputeError(null);
    } catch (error) {
      setUnpatchedComputeError(errorMessageOf(error));
    } finally {
      setUnpatchedComputeBusy(null);
    }
  }, [kernel.api, kernel.resources, unpatchedComputePrompt]);

  const handleUnpatchedComputeCancel = useCallback(() => {
    setUnpatchedComputePrompt(null);
    setUnpatchedComputeBusy(null);
    setUnpatchedComputeError(null);
  }, []);

  return (
    <>
      {fencePrompt ? (
        <NoDivergenceFenceDialog
          open
          pendingActionLabel={fencePrompt.pendingActionLabel}
          editedLineCount={fencePrompt.editedLineCount}
          editedLines={fencePrompt.editedLines}
          rebaseSafe={fencePrompt.rebaseSafe}
          rebaseDisabledReason={fencePrompt.rebaseDisabledReason}
          conflictSummary={fencePrompt.conflictSummary}
          busyChoice={fenceBusyChoice}
          errorMessage={fenceError}
          onChoose={handleFenceChoice}
        />
      ) : null}

      {consentPrompt ? (
        <ScriptExecuteConsentDialog
          open
          scriptPath={consentPrompt.scriptPath}
          tuple={consentPrompt.tuple}
          triggerReason={consentPrompt.triggerReason}
          busy={isApplying}
          onApprove={handleConsentApprove}
          onCancel={handleConsentCancel}
        />
      ) : null}

      {deleteImpactPrompt ? (
        <DeleteScriptImpactDialog
          open
          preview={deleteImpactPrompt.preview}
          onConfirmDelete={handleDeleteImpactConfirm}
          onKeepForManualEdit={handleDeleteImpactKeepManual}
          onCancel={handleDeleteImpactCancel}
        />
      ) : null}

      {unpatchedComputePrompt ? (
        <ScriptUnpatchedComputeDialog
          open
          unpatchedItems={unpatchedItems}
          canRegenerateFromScene={
            origin !== "user_file" && bufferSource === appliedSource
          }
          hasBufferEdits={bufferSource !== appliedSource}
          busyAction={unpatchedComputeBusy}
          errorMessage={unpatchedComputeError}
          onSyncScript={handleUnpatchedComputeSync}
          onComputeCanonicalFallback={handleUnpatchedComputeFallback}
          onCancel={handleUnpatchedComputeCancel}
        />
      ) : null}
    </>
  );
}
