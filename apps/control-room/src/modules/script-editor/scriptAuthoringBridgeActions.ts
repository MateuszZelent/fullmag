"use client";

import {
  MODEL_READINESS_PATH,
  MODEL_SCENE_PATH,
  MODEL_SCRIPT_PATH,
} from "@/kernel/api/apiPaths";
import type {
  SceneResource,
  ScriptSourceResponse,
  SessionFileEntryResource,
} from "@/kernel/api/apiTypes";
import {
  isScriptDiskConflictError,
  isScriptPathReadOnlyError,
  type ControlRoomApi,
} from "@/kernel/api/ControlRoomApi";
import type { AuthoringHistoryController } from "@/kernel/authoring/AuthoringHistoryController";
import type { ResourceInvalidationController } from "@/kernel/resources/ResourceInvalidationController";
import { saveAndBindScript } from "@/modules/start/public";

import {
  computeUtf8Sha256Hex,
  resolveDiskWritePolicy,
  resolveScriptOrigin,
} from "./scriptAuthoringBridgeHelpers";
import {
  buildR3BindingRevisionKey,
  buildR3SessionConsentKey,
  shouldPromptForScriptExecuteConsent,
  type R3ScriptConsentTuple,
} from "./ScriptConflictBanners";
import type {
  ScriptApplyActionInput,
  ScriptEditorActionResult,
  ScriptSaveActionInput,
} from "./scriptEditorHostActions";
import {
  scriptEditorStore,
  type ScriptSourceHydrationPayload,
} from "./scriptEditorStore";

export function sceneRevisionOf(
  scene: SceneResource | null | undefined,
): number | null {
  const rev = scene?.scene_revision ?? scene?.revision;
  return typeof rev === "number" && Number.isFinite(rev) ? rev : null;
}

export function defaultSuggestedFilename(scriptPath: string): string {
  const trimmed = scriptPath.trim();
  if (!trimmed) return "simulation.py";
  const normalized = trimmed.replace(/\\/g, "/");
  const idx = normalized.lastIndexOf("/");
  const base = idx >= 0 ? normalized.slice(idx + 1) : normalized;
  return base || "simulation.py";
}

export function errorMessageOf(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

export function buildHydrationPayloadFromResponse(
  data: ScriptSourceResponse,
  options: {
    readonly sessionId: string | null;
    readonly liveSceneRevision: number | null;
    readonly forceReplaceBuffer?: boolean;
    readonly overrideDiskDrift?: boolean;
    readonly preserveDirtyBufferAcrossRebind?: boolean;
  },
): ScriptSourceHydrationPayload {
  return {
    sessionId: options.sessionId ?? undefined,
    script_path: data.script_path,
    source: data.source,
    origin: resolveScriptOrigin(data.origin),
    managed_copy_path: data.managed_copy_path ?? null,
    canonical: Boolean(data.canonical),
    script_revision: data.script_revision ?? 0,
    scene_revision: data.scene_revision ?? null,
    live_scene_revision: options.liveSceneRevision ?? data.scene_revision ?? null,
    script_binding_id: data.script_binding_id ?? "",
    binding_revision: data.binding_revision ?? 0,
    source_sha256: data.source_sha256 ?? "",
    disk_sha256: data.disk_sha256 ?? null,
    disk_source: data.disk_source ?? null,
    disk_write_policy: resolveDiskWritePolicy(data.disk_write_policy),
    unsaved_to_disk: Boolean(data.unsaved_to_disk),
    disk_drift:
      options.overrideDiskDrift !== undefined
        ? options.overrideDiskDrift
        : Boolean(data.disk_drift),
    bindings: data.bindings ?? [],
    unpatched_scene_drift: Boolean(data.unpatched_scene_drift),
    forceReplaceBuffer: options.forceReplaceBuffer,
    preserveDirtyBufferAcrossRebind: options.preserveDirtyBufferAcrossRebind,
  };
}

export function clearSessionExecutionConsent(
  consentedExactKeys: Set<string>,
  consentedBindingKeys: Set<string>,
): void {
  consentedExactKeys.clear();
  consentedBindingKeys.clear();
  scriptEditorStore.revokeExecutionConsent();
}

export function recordSessionExecutionConsent(
  tuple: R3ScriptConsentTuple,
  consentedExactKeys: Set<string>,
  consentedBindingKeys: Set<string>,
): void {
  consentedExactKeys.add(buildR3SessionConsentKey(tuple));
  consentedBindingKeys.add(buildR3BindingRevisionKey(tuple));
  scriptEditorStore.recordExecutionConsent({
    scriptBindingId: tuple.scriptBindingId,
    bindingRevision: tuple.bindingRevision,
    scriptSha256: tuple.scriptSha256,
  });
}

export interface ExecuteApplyScriptDeps {
  readonly api: ControlRoomApi;
  readonly resources: ResourceInvalidationController;
  readonly authoringHistory?: AuthoringHistoryController;
  readonly sessionId: string | null;
  readonly sessionScopeKey: string | null;
  readonly authoringPin: string | null;
  readonly beforeScene: SceneResource | null;
  readonly consentedExactKeys: Set<string>;
  readonly consentedBindingKeys: Set<string>;
  readonly requestR3Consent: (
    scriptPath: string,
    tuple: R3ScriptConsentTuple,
    triggerReason: string,
  ) => Promise<boolean>;
  readonly onAppliedSceneRevision: (sceneRevision: number) => void;
  readonly setApplyingState: (applying: boolean) => void;
}

function resolveLocalAuthoringPin(
  api: ControlRoomApi,
  authoringPin: string | null | undefined,
): string | null | undefined {
  const allowed =
    typeof api.isLocalAuthoringPinAllowed === "function"
      ? api.isLocalAuthoringPinAllowed()
      : true;
  return allowed ? authoringPin : null;
}

export async function executeApplyScript(
  input: ScriptApplyActionInput | undefined,
  deps: ExecuteApplyScriptDeps,
): Promise<ScriptEditorActionResult> {
  const snap = scriptEditorStore.getSnapshot();
  const source = input?.source ?? snap.bufferSource;
  const bufferRevisionAtApply = input?.bufferRevision ?? snap.bufferRevision;
  if (snap.runLocked) {
    return {
      status: "failed",
      message:
        snap.runLockedReason ??
        "Cannot apply script changes while a simulation run is active.",
    };
  }

  const scriptSha256 = await computeUtf8Sha256Hex(source);
  const effectiveBindingId = snap.scriptBindingId || "session-script";
  const effectiveSessionScope =
    deps.sessionScopeKey ?? deps.sessionId ?? "current";
  const tuple: R3ScriptConsentTuple = {
    sessionScope: effectiveSessionScope,
    scriptBindingId: effectiveBindingId,
    bindingRevision: snap.bindingRevision,
    scriptSha256,
  };

  const needsConsent = shouldPromptForScriptExecuteConsent({
    tuple,
    origin: snap.origin,
    diskConflict: snap.diskConflict,
    consentedExactKeys: deps.consentedExactKeys,
    consentedBindingKeys: deps.consentedBindingKeys,
    isUserInSessionEdit: source !== snap.appliedSource && !snap.diskConflict,
  });

  if (needsConsent) {
    const triggerReason = snap.diskConflict
      ? "The backing script changed on disk. Review and explicitly authorize execution before applying."
      : "Applying this Python script executes it inside the Fullmag runtime. Confirm that you trust this file and its contents.";
    const approved = await deps.requestR3Consent(
      snap.scriptPath,
      tuple,
      triggerReason,
    );
    if (!approved) {
      return {
        status: "cancelled",
        message: "Script execution authorization cancelled.",
      };
    }
    recordSessionExecutionConsent(
      tuple,
      deps.consentedExactKeys,
      deps.consentedBindingKeys,
    );
  }

  const prevAppliedSource = snap.appliedSource;
  const prevAppliedSha = snap.appliedSourceSha256;
  const prevSceneRev = snap.appliedSceneRevision;
  const prevScriptRev = snap.scriptRevision;

  deps.setApplyingState(true);
  try {
    const response = await deps.api.model.applyScript(
      {
        source,
        base_scene_revision: snap.liveSceneRevision,
        expected_script_revision: snap.scriptRevision,
        consent: {
          executed_by_user: true,
          script_sha256: scriptSha256,
          script_binding_id: effectiveBindingId,
          binding_revision: snap.bindingRevision,
        },
      },
      {
        sessionScopeKey: deps.sessionScopeKey ?? undefined,
        authoringPin: resolveLocalAuthoringPin(deps.api, deps.authoringPin),
      },
    );

    deps.onAppliedSceneRevision(response.scene_revision);
    scriptEditorStore.markApplied({
      source,
      source_sha256: response.source_sha256,
      script_revision: response.script_revision,
      scene_revision: response.scene_revision,
      script_binding_id: response.script_binding_id,
      binding_revision: response.binding_revision,
      bindings: response.bindings,
      disk_sha256: response.disk_sha256 ?? null,
      unsaved_to_disk: response.unsaved_to_disk,
      bufferRevisionAtApply,
    });

    const confirmedTuple: R3ScriptConsentTuple = {
      sessionScope: effectiveSessionScope,
      scriptBindingId: response.script_binding_id,
      bindingRevision: response.binding_revision,
      scriptSha256: response.source_sha256,
    };
    recordSessionExecutionConsent(
      confirmedTuple,
      deps.consentedExactKeys,
      deps.consentedBindingKeys,
    );

    deps.resources.invalidate(MODEL_SCENE_PATH, response.scene_revision);
    deps.resources.invalidate(MODEL_SCRIPT_PATH, response.script_revision);
    deps.resources.invalidate(MODEL_READINESS_PATH, response.scene_revision);

    if (deps.authoringHistory && deps.beforeScene) {
      try {
        const afterScene = await deps.api.model.scene({
          sessionScopeKey: deps.sessionScopeKey ?? undefined,
        });
        deps.authoringHistory.record({
          before: deps.beforeScene,
          after: afterScene,
          committedRevision: response.scene_revision,
          label: "Apply Python script",
          scriptBefore: prevAppliedSource,
          scriptAfter: source,
          scriptBeforeSha256: prevAppliedSha,
          scriptAfterSha256: response.source_sha256,
          sceneRevisionBefore: prevSceneRev,
          sceneRevisionAfter: response.scene_revision,
          scriptRevisionBefore: prevScriptRev,
          scriptRevisionAfter: response.script_revision,
        });
      } catch {
        // Non-fatal if scene follow-up read fails; apply itself succeeded.
      }
    }

    return {
      status: "completed",
      message: "Applied Python script to scene.",
    };
  } catch (error) {
    return {
      status: "failed",
      message: errorMessageOf(error),
    };
  } finally {
    deps.setApplyingState(false);
  }
}

import type {
  ServerFileBrowserRequest,
  ServerFileBrowserSelection,
} from "@/kernel/runtime/serverFileBrowserBridge";

export interface ExecuteSaveScriptDeps {
  readonly api: ControlRoomApi;
  readonly resources: ResourceInvalidationController;
  readonly authoringHistory?: AuthoringHistoryController;
  readonly sessionId?: string | null;
  readonly sessionScopeKey: string | null;
  readonly authoringPin?: string | null;
  readonly liveScene?: SceneResource | null;
  readonly consentedExactKeys: Set<string>;
  readonly consentedBindingKeys: Set<string>;
  readonly refetchScript: () => void;
  readonly canUseLocalDesktopFs?: boolean;
  readonly hasServerFileBrowserHost?: () => boolean;
  readonly requestServerFileBrowser?: (
    request: ServerFileBrowserRequest,
  ) => Promise<ServerFileBrowserSelection | null>;
}

export async function executeSaveScript(
  input: ScriptSaveActionInput,
  deps: ExecuteSaveScriptDeps,
): Promise<ScriptEditorActionResult> {
  const snap = scriptEditorStore.getSnapshot();
  const scope = deps.sessionScopeKey ?? undefined;

  if (
    snap.diskWritePolicy === "host_dialog_required" &&
    input.target === "session_script"
  ) {
    const allowDesktopDialog = deps.canUseLocalDesktopFs ?? true;
    const canUseServerSaveAs =
      Boolean(deps.hasServerFileBrowserHost?.()) &&
      typeof deps.requestServerFileBrowser === "function" &&
      typeof deps.api.model?.saveScriptAs === "function";
    if (!allowDesktopDialog || canUseServerSaveAs) {
      if (!canUseServerSaveAs || !deps.requestServerFileBrowser) {
        return {
          status: "failed",
          message:
            "Saving and binding a script on a remote server requires the server file browser.",
        };
      }
      try {
        const selection = await deps.requestServerFileBrowser({
          allowCreateFolder: true,
          allowUpload: false,
          confirmLabel: "Save & Bind",
          defaultExtension: ".py",
          extensions: [".py"],
          initialFileName: defaultSuggestedFilename(snap.scriptPath),
          mode: "save-file",
          title: "Save Script As",
        });
        if (!selection) {
          return {
            status: "cancelled",
            message: "Save & Bind dialog cancelled.",
          };
        }
        const saved = await deps.api.model.saveScriptAs(
          {
            bind_session: true,
            overwrite: Boolean(selection.overwrite),
            source: input.source,
            target_path: selection.path,
          },
          { sessionScopeKey: scope },
        );
        clearSessionExecutionConsent(
          deps.consentedExactKeys,
          deps.consentedBindingKeys,
        );
        if (typeof deps.api.model?.getScript === "function") {
          const fresh = await deps.api.model.getScript({ sessionScopeKey: scope });
          scriptEditorStore.hydrateFromServer(
            buildHydrationPayloadFromResponse(fresh, {
              sessionId: deps.sessionId ?? snap.sessionId,
              liveSceneRevision:
                sceneRevisionOf(deps.liveScene) ?? snap.liveSceneRevision,
              preserveDirtyBufferAcrossRebind: true,
            }),
          );
          if (
            typeof fresh.script_revision === "number" &&
            Number.isFinite(fresh.script_revision)
          ) {
            deps.authoringHistory?.syncScriptRevision(fresh.script_revision);
            deps.resources.invalidate(MODEL_SCRIPT_PATH, fresh.script_revision);
          } else {
            deps.refetchScript();
          }
        } else {
          deps.authoringHistory?.syncScriptRevision(saved.script_revision);
          deps.resources.invalidate(MODEL_SCRIPT_PATH, saved.script_revision);
          deps.refetchScript();
        }
        return {
          status: "completed",
          message: `Saved and bound ${saved.saved_path}.`,
        };
      } catch (error) {
        return {
          status: "failed",
          message: errorMessageOf(error),
        };
      }
    }
    try {
      const item = await saveAndBindScript({
        suggestedName: defaultSuggestedFilename(snap.scriptPath),
        text: input.source,
        sessionScopeKey: scope ?? null,
      });
      if (!item) {
        return {
          status: "cancelled",
          message: "Save & Bind dialog cancelled.",
        };
      }
      if (typeof deps.api.model?.getScript === "function") {
        let fresh = await deps.api.model.getScript({ sessionScopeKey: scope });
        const desktopAlreadyBound =
          (fresh.script_binding_id ?? "") !== snap.scriptBindingId ||
          (fresh.binding_revision ?? 0) !== snap.bindingRevision ||
          resolveDiskWritePolicy(fresh.disk_write_policy) !==
            "host_dialog_required";
        if (
          !desktopAlreadyBound &&
          typeof deps.api.model?.bindScript === "function"
        ) {
          await deps.api.model.bindScript(
            { workspace_item_id: String(item.id) },
            {
              sessionScopeKey: scope,
              authoringPin: resolveLocalAuthoringPin(deps.api, deps.authoringPin),
            },
          );
          fresh = await deps.api.model.getScript({ sessionScopeKey: scope });
        }
        clearSessionExecutionConsent(
          deps.consentedExactKeys,
          deps.consentedBindingKeys,
        );
        scriptEditorStore.hydrateFromServer(
          buildHydrationPayloadFromResponse(fresh, {
            sessionId: deps.sessionId ?? snap.sessionId,
            liveSceneRevision:
              sceneRevisionOf(deps.liveScene) ?? snap.liveSceneRevision,
            preserveDirtyBufferAcrossRebind: true,
          }),
        );
        if (
          typeof fresh.script_revision === "number" &&
          Number.isFinite(fresh.script_revision)
        ) {
          deps.authoringHistory?.syncScriptRevision(fresh.script_revision);
          deps.resources.invalidate(MODEL_SCRIPT_PATH, fresh.script_revision);
        } else {
          deps.refetchScript();
        }
      } else {
        deps.refetchScript();
      }
      return {
        status: "completed",
        message: `Saved and bound ${item.name || "script file"}.`,
      };
    } catch (error) {
      return {
        status: "failed",
        message: errorMessageOf(error),
      };
    }
  }

  try {
    const response = await deps.api.model.saveScript(
      {
        source: input.source,
        target: input.target,
        expected_disk_sha256:
          input.target === "managed_copy" || input.forceOverwrite
            ? null
            : snap.diskSha256,
        force_overwrite: Boolean(input.forceOverwrite),
      },
      { sessionScopeKey: scope },
    );
    const resolvedTarget =
      response.target === "managed_copy" ? "managed_copy" : "session_script";
    scriptEditorStore.markSavedToDisk({
      target: resolvedTarget,
      savedPath: response.saved_path,
      diskSha256: response.disk_sha256,
      diskSource: resolvedTarget === "managed_copy" ? undefined : input.source,
      scriptRevision: response.script_revision,
      unsavedToDisk: Boolean(response.unsaved_to_disk),
      diskDrift: Boolean(response.disk_drift),
    });
    deps.authoringHistory?.syncScriptRevision(response.script_revision);
    deps.resources.invalidate(MODEL_SCRIPT_PATH, response.script_revision);
    return {
      status: "completed",
      message:
        resolvedTarget === "managed_copy"
          ? `Exported managed copy to ${response.saved_path}.`
          : "Saved script to disk.",
    };
  } catch (error) {
    if (isScriptDiskConflictError(error)) {
      clearSessionExecutionConsent(
        deps.consentedExactKeys,
        deps.consentedBindingKeys,
      );
      scriptEditorStore.markDiskConflict({
        diskSha256: error.details.actual_disk_sha256,
        diskSource: error.details.disk_source,
      });
      return {
        status: "failed",
        message:
          "Disk conflict: the script changed externally. Compare Diff, Reload from Disk, or Keep Buffer.",
      };
    }
    if (isScriptPathReadOnlyError(error)) {
      return {
        status: "failed",
        message:
          "Script path is mounted read-only in this container. Export a managed copy instead.",
      };
    }
    return {
      status: "failed",
      message: errorMessageOf(error),
    };
  }
}

/** Attach the file to the session, then stage its bytes for review. Bind alone
 * changes the save target, while the applied source still describes the scene. */
export async function bindSessionScript(
  api: ControlRoomApi,
  entry: Pick<SessionFileEntryResource, "absolute_path" | "relative_path">,
  sessionId: string,
  sessionScopeKey: string,
  authoringPin: string | null,
  onBindingStart: () => void,
  isCurrent: () => boolean,
): Promise<void> {
  const options = { sessionScopeKey };
  const editor = () => {
    const current = scriptEditorStore.getSnapshot();
    if (!isCurrent() || !current.hydrated || current.sessionId !== sessionId || current.runLocked) {
      throw new Error("Wait for the current session's script editor to be ready.");
    }
    if (current.bufferSource !== current.appliedSource || current.diskConflict) {
      throw new Error("Review pending script changes in Code before binding another file.");
    }
    return current;
  };

  const initial = editor();
  if (initial.unsavedToDisk && initial.diskSha256 && initial.scriptPath !== entry.absolute_path) {
    throw new Error("Save the current script before binding another file.");
  }
  const file = await api.sessionFiles.readText(entry.relative_path, options);
  if (file.truncated || !file.sha256 || file.absolute_path !== entry.absolute_path || file.relative_path !== entry.relative_path) {
    throw new Error("The selected script could not be read in full. No file was bound.");
  }
  const before = editor();
  if (before.bufferRevision !== initial.bufferRevision ||
      before.bindingRevision !== initial.bindingRevision || before.scriptRevision !== initial.scriptRevision) {
    throw new Error("The active script changed. Refresh the session files and try again.");
  }
  onBindingStart();
  const bound = await api.model.bindScript(
    { server_path: entry.absolute_path },
    { ...options, authoringPin: resolveLocalAuthoringPin(api, authoringPin) },
  ).catch(async (error) => {
    // The server can commit a rebind even if the response is lost. Reconcile
    // only the immediate successor for this exact path and file digest.
    const fresh = await api.model.getScript(options);
    if (fresh.script_path !== file.absolute_path || fresh.disk_sha256 !== file.sha256 ||
        fresh.binding_revision !== before.bindingRevision + 1 ||
        fresh.script_revision !== before.scriptRevision + 1 || !fresh.script_binding_id) {
      throw error;
    }
    return {
      script_binding_id: fresh.script_binding_id,
      binding_revision: fresh.binding_revision,
      script_revision: fresh.script_revision,
      disk_sha256: fresh.disk_sha256,
    };
  });
  const applied = await api.model.getScript(options);
  const current = editor();
  if (
    current.bufferRevision !== initial.bufferRevision ||
    applied.disk_drift ||
    applied.script_path !== file.absolute_path ||
    file.sha256 !== bound.disk_sha256 ||
    file.sha256 !== applied.disk_sha256 ||
    applied.script_binding_id !== bound.script_binding_id ||
    applied.binding_revision !== bound.binding_revision ||
    applied.script_revision !== bound.script_revision ||
    current.scriptRevision > bound.script_revision ||
    current.bindingRevision > bound.binding_revision
  ) {
    throw new Error("The bound script changed. Review the file and bind it again before saving.");
  }
  scriptEditorStore.resolveDiskConflict({
    action: "reload_disk_into_buffer",
    diskSource: file.content,
    diskSha256: file.sha256,
    appliedPayload: buildHydrationPayloadFromResponse(applied, {
      sessionId,
      liveSceneRevision: current.liveSceneRevision,
    }),
  });
}

export async function executeReloadScript(deps: {
  readonly api: ControlRoomApi;
  readonly sessionId: string | null;
  readonly sessionScopeKey: string | null;
  readonly liveScene: SceneResource | null;
  readonly consentedExactKeys: Set<string>;
  readonly consentedBindingKeys: Set<string>;
}): Promise<ScriptEditorActionResult> {
  try {
    const prevSnap = scriptEditorStore.getSnapshot();
    const fresh = await deps.api.model.getScript({
      sessionScopeKey: deps.sessionScopeKey ?? undefined,
    });
    const resolvedDiskSource =
      typeof fresh.disk_source === "string"
        ? fresh.disk_source
        : prevSnap.diskSource;
    const hadDiskDrift = Boolean(fresh.disk_drift) || prevSnap.diskConflict;

    if (hadDiskDrift) {
      if (resolvedDiskSource === null) {
        return {
          status: "failed",
          message:
            "Disk file contents are unavailable to reload safely (file may exceed 8 MiB or be unreadable).",
        };
      }
      clearSessionExecutionConsent(
        deps.consentedExactKeys,
        deps.consentedBindingKeys,
      );
      scriptEditorStore.resolveDiskConflict({
        action: "reload_disk_into_buffer",
        diskSource: resolvedDiskSource,
        diskSha256: fresh.disk_sha256 ?? prevSnap.diskSha256,
        appliedPayload: buildHydrationPayloadFromResponse(fresh, {
          sessionId: deps.sessionId,
          liveSceneRevision: sceneRevisionOf(deps.liveScene),
          forceReplaceBuffer: false,
          overrideDiskDrift: false,
        }),
      });
      return {
        status: "completed",
        message:
          "Reloaded disk file into editor buffer. Review and Apply to Scene to execute.",
      };
    }

    clearSessionExecutionConsent(
      deps.consentedExactKeys,
      deps.consentedBindingKeys,
    );
    scriptEditorStore.resolveDiskConflict({
      action: "reload",
      payload: buildHydrationPayloadFromResponse(fresh, {
        sessionId: deps.sessionId,
        liveSceneRevision: sceneRevisionOf(deps.liveScene),
        forceReplaceBuffer: true,
        overrideDiskDrift: false,
      }),
    });
    return { status: "completed", message: "Reloaded script from disk." };
  } catch (error) {
    return { status: "failed", message: errorMessageOf(error) };
  }
}
