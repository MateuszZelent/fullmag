import { describe, expect, it, vi } from "vitest";

import type { SceneResource } from "../api/apiTypes";
import type { CommandContext } from "../commands/commandTypes";

import {
  AUTHORING_HISTORY_MAX_ENTRIES,
  AuthoringHistoryController,
  type AuthoringHistoryPairedRestoreRequest,
  type AuthoringHistoryPairedRestoreResponse,
} from "./AuthoringHistoryController";
import {
  isPendingScriptBufferConfirmationError,
  PendingFormRegistry,
  PendingScriptBufferConfirmationError,
  type PendingForm,
} from "./PendingFormRegistry";
import {
  studyComputeDraftBlockDetail,
  studyComputeDraftBlockedReason,
} from "./studyComputeDraftGuard";

function makeScene(revision: number, marker: string): SceneResource {
  return {
    analysis: {},
    editor: { marker },
    revision,
    scene: {
      authoring_schema: "scene.v2",
      id: "scene-sync-test",
      name: "Script sync test",
      source_of_truth: "test",
    },
    version: "scene.v2",
  } as SceneResource;
}

function makeScriptBufferForm(patch: Partial<PendingForm> = {}): PendingForm {
  return {
    apply: vi.fn(async () => true),
    applying: false,
    dirty: true,
    mode: "scriptBuffer",
    reset: vi.fn(async () => undefined),
    valid: true,
    ...patch,
  };
}

describe("PendingFormRegistry scriptBuffer mode (Review Focus #3)", () => {
  it("NEVER silently resets a dirty scriptBuffer on prepareTransition({ applyPendingChanges: false })", async () => {
    const registry = new PendingFormRegistry();
    const owner = Symbol("script-editor-buffer");
    const resetSpy = vi.fn(async () => undefined);
    const applySpy = vi.fn(async () => true);

    registry.register(
      owner,
      makeScriptBufferForm({ apply: applySpy, reset: resetSpy }),
    );

    const snapshot = registry.getTransitionSnapshot();
    expect(snapshot.scriptBufferDirtyOwnerCount).toBe(1);
    expect(snapshot.requiresScriptBufferConfirmation).toBe(true);
    expect(snapshot.computeDirtyOwnerCount).toBe(1);
    expect(snapshot.canApplyPendingChanges).toBe(true);

    const evaluation = registry.evaluateTransition({ applyPendingChanges: false });
    expect(evaluation).toEqual({
      status: "confirmation_required",
      reason: expect.stringContaining("Python script buffer has unapplied edits"),
      dirtyScriptBufferCount: 1,
      actions: ["apply_script", "discard_script_edits"],
    });

    // Simulating New Problem / Open Project / Open Saved Results / ScriptProjectActivation
    let caught: unknown = null;
    try {
      await registry.prepareTransition({ applyPendingChanges: false });
    } catch (error) {
      caught = error;
    }

    expect(caught).toBeInstanceOf(PendingScriptBufferConfirmationError);
    expect(isPendingScriptBufferConfirmationError(caught)).toBe(true);
    expect(resetSpy).not.toHaveBeenCalled();
    expect(applySpy).not.toHaveBeenCalled();

    // After user explicitly discards script edits (marks clean), transition proceeds
    registry.update(
      owner,
      makeScriptBufferForm({ dirty: false, apply: applySpy, reset: resetSpy }),
    );
    expect(registry.evaluateTransition({ applyPendingChanges: false })).toEqual({
      status: "ready",
    });
    const guard = await registry.prepareTransition({ applyPendingChanges: false });
    guard.release();
  });

  it("applies a valid dirty scriptBuffer when prepareTransition({ applyPendingChanges: true }) is explicitly chosen", async () => {
    const registry = new PendingFormRegistry();
    const owner = Symbol("script-editor-buffer");
    const formRef = makeScriptBufferForm();
    formRef.apply = vi.fn(async () => {
      registry.update(owner, { ...formRef, dirty: false });
      return true;
    });
    registry.register(owner, formRef);

    const guard = await registry.prepareTransition({ applyPendingChanges: true });
    expect(formRef.apply).toHaveBeenCalledOnce();
    expect(formRef.reset).not.toHaveBeenCalled();
    guard.release();
  });
});

describe("studyComputeDraftGuard scriptBuffer awareness", () => {
  it("returns dedicated actionable Compute block reason and 2-action intent for dirty scriptBuffer", () => {
    const registry = new PendingFormRegistry();
    registry.register(Symbol("script-buffer"), makeScriptBufferForm());

    const context = {
      pendingForms: registry,
      sessionScopeKey: "scope-1",
    } as unknown as CommandContext;

    const detail = studyComputeDraftBlockDetail(context);
    expect(detail).toEqual({
      kind: "scriptBuffer",
      reason: expect.stringContaining("Apply Script & Compute"),
      actions: ["apply_script_and_compute", "discard_script_edits"],
    });
    expect(studyComputeDraftBlockedReason(context)).toContain("Discard Script Edits");
  });

  it("returns dedicated wait reason while scriptBuffer apply is in flight", () => {
    const registry = new PendingFormRegistry();
    registry.register(
      Symbol("script-buffer"),
      makeScriptBufferForm({ applying: true }),
    );

    const context = {
      pendingForms: registry,
      sessionScopeKey: "scope-1",
    } as unknown as CommandContext;

    expect(studyComputeDraftBlockDetail(context)).toEqual({
      kind: "scriptBuffer",
      reason: "Wait for Python script edits to finish applying before starting Compute.",
    });
  });
});

describe("AuthoringHistoryController paired Scene + Script undo/redo (ADR 0091)", () => {
  it("atomically restores BOTH SceneDocument and exact historical script bytes (with comments) via paired restorer without commitTransaction", async () => {
    let currentScene = makeScene(2, "after");
    const scriptBefore = [
      "# %% Permalloy film — keep this comment!",
      "NM = 1e-9",
      "film.thickness = 20 * NM  # initial thickness",
      "",
    ].join("\n");
    const scriptAfter = [
      "# %% Permalloy film — keep this comment!",
      "NM = 1e-9",
      "film.thickness = 25 * NM  # initial thickness",
      "",
    ].join("\n");

    const commitTransaction = vi.fn();
    const restorePaired = vi.fn(
      async (
        req: AuthoringHistoryPairedRestoreRequest,
      ): Promise<AuthoringHistoryPairedRestoreResponse> => {
        const nextRev = req.expected_scene_revision + 1;
        const nextScriptRev = (req.expected_script_revision ?? 0) + 1;
        currentScene = makeScene(
          nextRev,
          req.direction === "undo" ? "before" : "after",
        );
        return {
          committed_scene: currentScene,
          scene_revision: nextRev,
          script_revision: nextScriptRev,
          applied_source: req.applied_source,
          applied_source_sha256: req.applied_source_sha256,
        };
      },
    );
    const onScriptRestored = vi.fn();

    const api = {
      model: {
        commitTransaction,
        scene: vi.fn(async () => currentScene),
      },
    };
    const resources = { getRevision: vi.fn(() => null), invalidate: vi.fn() } as never;
    const history = new AuthoringHistoryController(api, resources);
    history.setPairedSnapshotRestorer(restorePaired, onScriptRestored);

    history.record({
      before: makeScene(1, "before"),
      after: makeScene(2, "after"),
      committedRevision: 2,
      sceneRevisionBefore: 1,
      sceneRevisionAfter: 2,
      scriptBefore,
      scriptAfter,
      scriptBeforeSha256: "1".repeat(64),
      scriptAfterSha256: "2".repeat(64),
      scriptRevisionBefore: 10,
      scriptRevisionAfter: 11,
      label: "Update film thickness",
    });

    await expect(history.undo("scope-1")).resolves.toMatchObject({
      status: "completed",
      message: "Undid Update film thickness.",
    });

    expect(commitTransaction).not.toHaveBeenCalled();
    expect(restorePaired).toHaveBeenCalledWith(
      expect.objectContaining({
        expected_scene_revision: 2,
        expected_script_revision: 11,
        applied_source: scriptBefore,
        applied_source_sha256: "1".repeat(64),
        target_scene_revision: 1,
        direction: "undo",
      }),
      { sessionScopeKey: "scope-1" },
    );
    expect(onScriptRestored).toHaveBeenCalledWith({
      appliedSource: scriptBefore,
      appliedSourceSha256: "1".repeat(64),
      sceneRevision: 3,
      scriptRevision: 12,
      direction: "undo",
    });

    // Redo restores exact scriptAfter with bumped expected revisions
    await expect(history.redo("scope-1")).resolves.toMatchObject({
      status: "completed",
      message: "Redid Update film thickness.",
    });
    expect(restorePaired).toHaveBeenLastCalledWith(
      expect.objectContaining({
        expected_scene_revision: 3,
        expected_script_revision: 12,
        applied_source: scriptAfter,
        applied_source_sha256: "2".repeat(64),
        target_scene_revision: 2,
        direction: "redo",
      }),
      { sessionScopeKey: "scope-1" },
    );
  });

  it("caps undo history at 50 entries and falls back to replace_scene when script snapshots are absent", async () => {
    let currentScene = makeScene(56, "edit-55");
    const commitTransaction = vi.fn(async (req: { base_revision?: number | null }) => {
      const nextRev = (req.base_revision ?? 0) + 1;
      currentScene = makeScene(nextRev, "restored");
      return {
        committed_scene: currentScene,
        scene_revision: nextRev,
        transaction_kind: "replace_scene",
      };
    });
    const restorePaired = vi.fn();
    const api = {
      model: {
        commitTransaction,
        scene: vi.fn(async () => currentScene),
      },
    };
    const resources = { getRevision: vi.fn(() => null), invalidate: vi.fn() } as never;
    const history = new AuthoringHistoryController(api, resources);
    history.setPairedSnapshotRestorer(restorePaired);

    for (let i = 1; i <= 55; i += 1) {
      history.record({
        before: makeScene(i, `edit-${i - 1}`),
        after: makeScene(i + 1, `edit-${i}`),
        committedRevision: i + 1,
        label: `Edit #${i}`,
      });
    }

    expect(AUTHORING_HISTORY_MAX_ENTRIES).toBe(50);
    expect(history.getStackDepth()).toEqual({ undo: 50, redo: 0 });
    expect(history.getSnapshot().undoLabel).toBe("Edit #55");

    // No scriptBefore/scriptAfter recorded -> transparently falls back to replace_scene
    await expect(history.undo()).resolves.toMatchObject({ status: "completed" });
    expect(restorePaired).not.toHaveBeenCalled();
    expect(commitTransaction).toHaveBeenCalledOnce();
  });

  it("propagates bumped scene & script revisions across multi-step paired Undo -> Undo -> Redo -> Redo", async () => {
    let currentScene = makeScene(3, "v2");
    const v0 = "# %% Cell\nfilm.thickness = 10 * NM\n";
    const v1 = "# %% Cell\nfilm.thickness = 20 * NM\n";
    const v2 = "# %% Cell\nfilm.thickness = 30 * NM\n";

    const restorePaired = vi.fn(
      async (
        req: AuthoringHistoryPairedRestoreRequest,
      ): Promise<AuthoringHistoryPairedRestoreResponse> => {
        const nextSceneRev = req.expected_scene_revision + 1;
        const nextScriptRev = (req.expected_script_revision ?? 0) + 1;
        currentScene = makeScene(nextSceneRev, `rev-${nextSceneRev}`);
        return {
          committed_scene: currentScene,
          scene_revision: nextSceneRev,
          script_revision: nextScriptRev,
          applied_source: req.applied_source,
          applied_source_sha256: req.applied_source_sha256,
        };
      },
    );
    const api = {
      model: {
        commitTransaction: vi.fn(),
        scene: vi.fn(async () => currentScene),
      },
    };
    const resources = { getRevision: vi.fn(() => null), invalidate: vi.fn() } as never;
    const history = new AuthoringHistoryController(api, resources);
    history.setPairedSnapshotRestorer(restorePaired);

    history.record({
      before: makeScene(1, "v0"),
      after: makeScene(2, "v1"),
      committedRevision: 2,
      sceneRevisionBefore: 1,
      sceneRevisionAfter: 2,
      scriptBefore: v0,
      scriptAfter: v1,
      scriptBeforeSha256: "0".repeat(64),
      scriptAfterSha256: "1".repeat(64),
      scriptRevisionBefore: 10,
      scriptRevisionAfter: 11,
      label: "Edit #1",
    });
    history.record({
      before: makeScene(2, "v1"),
      after: makeScene(3, "v2"),
      committedRevision: 3,
      sceneRevisionBefore: 2,
      sceneRevisionAfter: 3,
      scriptBefore: v1,
      scriptAfter: v2,
      scriptBeforeSha256: "1".repeat(64),
      scriptAfterSha256: "2".repeat(64),
      scriptRevisionBefore: 11,
      scriptRevisionAfter: 12,
      label: "Edit #2",
    });

    // Undo #1: rev (3, 12) -> (4, 13), restores v1
    await expect(history.undo()).resolves.toMatchObject({ status: "completed", message: "Undid Edit #2." });
    expect(restorePaired).toHaveBeenNthCalledWith(
      1,
      expect.objectContaining({
        expected_scene_revision: 3,
        expected_script_revision: 12,
        applied_source: v1,
        direction: "undo",
      }),
      undefined,
    );

    // Undo #2: rev (4, 13) -> (5, 14), restores v0 (must NOT fail on stale rev 2/11!)
    await expect(history.undo()).resolves.toMatchObject({ status: "completed", message: "Undid Edit #1." });
    expect(restorePaired).toHaveBeenNthCalledWith(
      2,
      expect.objectContaining({
        expected_scene_revision: 4,
        expected_script_revision: 13,
        applied_source: v0,
        direction: "undo",
      }),
      undefined,
    );

    // Redo #1: rev (5, 14) -> (6, 15), restores v1
    await expect(history.redo()).resolves.toMatchObject({ status: "completed", message: "Redid Edit #1." });
    expect(restorePaired).toHaveBeenNthCalledWith(
      3,
      expect.objectContaining({
        expected_scene_revision: 5,
        expected_script_revision: 14,
        applied_source: v1,
        direction: "redo",
      }),
      undefined,
    );

    // Redo #2: rev (6, 15) -> (7, 16), restores v2 (must NOT fail on stale rev 4/13!)
    await expect(history.redo()).resolves.toMatchObject({ status: "completed", message: "Redid Edit #2." });
    expect(restorePaired).toHaveBeenNthCalledWith(
      4,
      expect.objectContaining({
        expected_scene_revision: 6,
        expected_script_revision: 15,
        applied_source: v2,
        direction: "redo",
      }),
      undefined,
    );
  });
});
