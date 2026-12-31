import { describe, expect, it } from "vitest";

import type { AnalysisSource } from "../analysisContextTypes";
import { ANALYZE_STARTER_TEMPLATES } from "./analyzeTemplates";
import {
  createAnalyzeWorkspaceStore,
  selectActiveAnalyticalModel,
  selectActiveFolder,
  selectActiveInstance,
  selectActiveSource,
} from "./analyzeWorkspaceStore";

const SOURCE_A: AnalysisSource = {
  kind: "saved-run",
  id: "saved-run:run-a",
  runId: "run-a",
  folderPath: "/runs/run-a",
  label: "Run A (Permalloy)",
  discretization: "fdm",
};

const SOURCE_B: AnalysisSource = {
  kind: "saved-run",
  id: "saved-run:run-b",
  runId: "run-b",
  folderPath: "/runs/run-b",
  label: "Run B (CoFeB)",
  discretization: "fem",
};

describe("AnalyzeWorkspaceStore (Stage 1C)", () => {
  it("isolates two independent FFT instances on the same source with separate draftParams, targetScope, and presentation", () => {
    const store = createAnalyzeWorkspaceStore();
    store.registerSource(SOURCE_A, { revision: "rev-1", select: true });
    expect(selectActiveSource(store.get())?.id).toBe(SOURCE_A.id);

    const fft1 = store.createDraftInstance({
      moduleId: "analysis.fft-spectrum",
      label: "FFT Layer 1",
      sourceId: SOURCE_A.id,
      sourceRevision: "rev-1",
      targetScope: { kind: "ferromagnet", objectId: "layer-1", objectLabel: "Layer 1" },
      draftParams: { component: "mx", window: "hann", zeroPadFactor: 2 },
    });
    const fft2 = store.createDraftInstance({
      moduleId: "analysis.fft-spectrum",
      label: "FFT Layer 2",
      sourceId: SOURCE_A.id,
      sourceRevision: "rev-1",
      targetScope: { kind: "ferromagnet", objectId: "layer-2", objectLabel: "Layer 2" },
      draftParams: { component: "mz", window: "blackman", zeroPadFactor: 4 },
    });

    expect(fft1.instanceId).not.toBe(fft2.instanceId);
    expect(selectActiveInstance(store.get())?.instanceId).toBe(fft2.instanceId);

    // Mutating fft1 never affects fft2
    store.patchInstanceDraftParams(fft1.instanceId, { window: "rect", zeroPadFactor: 8 });
    const latest1 = store.get().instances.find((i) => i.instanceId === fft1.instanceId)!;
    const latest2 = store.get().instances.find((i) => i.instanceId === fft2.instanceId)!;
    expect(latest1.draftParams.window).toBe("rect");
    expect(latest1.draftParams.zeroPadFactor).toBe(8);
    expect(latest2.draftParams.window).toBe("blackman");
    expect(latest2.draftParams.zeroPadFactor).toBe(4);
    expect(latest1.targetScope).toMatchObject({ kind: "ferromagnet", objectId: "layer-1" });
    expect(latest2.targetScope).toMatchObject({ kind: "ferromagnet", objectId: "layer-2" });
  });

  it("supports duplicate, rename, folder promotion on delete, and reorder WITHOUT marking ready instances stale", () => {
    const store = createAnalyzeWorkspaceStore();
    store.registerSource(SOURCE_A, { revision: "rev-1" });
    const folder = store.createFolder({ label: "Spin Waves", section: "analyses" });
    const instA = store.createDraftInstance({
      moduleId: "analysis.fft-spectrum",
      label: "FFT A",
      folderId: folder.folderId,
      sourceId: SOURCE_A.id,
      draftParams: { window: "hann" },
    });

    // Complete compute so instA is "ready"
    store.beginInstanceCompute(instA.instanceId, {
      attemptId: "att-1",
      operation: "temporal_fft",
    });
    store.markInstanceComputed(instA.instanceId, {
      attemptId: "att-1",
      resultDatasetId: "ds-fft-a",
      views: [],
    });
    expect(store.get().instances.find((i) => i.instanceId === instA.instanceId)?.status).toBe("ready");

    // Duplicate creates an independent draft copy
    const dup = store.duplicateInstance(instA.instanceId)!;
    expect(dup.instanceId).not.toBe(instA.instanceId);
    expect(dup.status).toBe("draft");
    expect(dup.folderId).toBe(folder.folderId);

    // Rename & View presentation changes NEVER mark ready instance stale
    store.renameInstance(instA.instanceId, "FFT A Renamed");
    store.updateInstancePresentation(instA.instanceId, { yScale: "log", lineStyle: "dashed" });
    expect(store.get().instances.find((i) => i.instanceId === instA.instanceId)?.status).toBe("ready");

    // Drag / keyboard reorder NEVER marks ready instance stale
    expect(store.reorderNode("analysis-instance", dup.instanceId, { direction: "up" })).toBe(true);
    const afterReorder = store.get().instances.find((i) => i.instanceId === instA.instanceId)!;
    expect(afterReorder.status).toBe("ready");
    expect(afterReorder.sortOrder).toBe(1);

    // Deleting folder promotes children up one level without deleting them
    store.deleteFolder(folder.folderId);
    expect(store.get().folders).toHaveLength(0);
    expect(store.get().instances).toHaveLength(2);
    expect(store.get().instances.every((i) => i.folderId === null)).toBe(true);
    expect(store.get().instances.find((i) => i.instanceId === instA.instanceId)?.status).toBe("ready");
  });

  it("enforces folder cycle guards, DAG cycle rejection, and consumer-guarded deletion", () => {
    const store = createAnalyzeWorkspaceStore();
    store.registerSource(SOURCE_A, { revision: "rev-1" });

    // Folder cycle guard
    const parent = store.createFolder({ label: "Parent", section: "analyses" });
    const child = store.createFolder({
      label: "Child",
      section: "analyses",
      parentFolderId: parent.folderId,
    });
    const cycleFolderMove = store.moveNodeToFolder("folder", parent.folderId, child.folderId);
    expect(cycleFolderMove.ok).toBe(false);
    expect(
      selectActiveFolder({
        ...store.get(),
        selection: { kind: "folder", folderId: parent.folderId },
      })?.parentFolderId,
    ).toBeNull();

    // Consumer-guarded instance deletion & DAG cycle rejection
    const producer = store.createDraftInstance({
      moduleId: "analysis.space-time-fft",
      label: "Space-Time FFT",
      sourceId: SOURCE_A.id,
    });
    const consumer = store.createDraftInstance({
      moduleId: "analysis.dispersion",
      label: "Dispersion",
      inputBindings: [
        {
          kind: "instance_output",
          instanceId: producer.instanceId,
          outputId: "dsf",
          outputRevision: "1",
        },
      ],
    });

    // Attempting to make producer depend on consumer creates a cycle -> rejected!
    const cycleDraft = store.updateInstanceDraft(producer.instanceId, {
      inputBindings: [
        {
          kind: "instance_output",
          instanceId: consumer.instanceId,
          outputId: "dispersion",
          outputRevision: "1",
        },
      ],
    });
    expect(cycleDraft.ok).toBe(false);
    if (!cycleDraft.ok) {
      expect(cycleDraft.reason).toMatch(/cycle/i);
    }

    // Deleting producer while consumer references it is blocked and reports consumer
    const blockedInst = store.deleteInstance(producer.instanceId);
    expect(blockedInst.ok).toBe(false);
    if (!blockedInst.ok) {
      expect(blockedInst.consumers.map((c) => c.instanceId)).toContain(consumer.instanceId);
    }

    // Removing source while producer binds it is blocked
    const blockedSrc = store.removeSource(SOURCE_A.id);
    expect(blockedSrc.ok).toBe(false);
    if (!blockedSrc.ok) {
      expect(blockedSrc.consumers.map((c) => c.instanceId)).toContain(producer.instanceId);
    }

    // Deleting analytical model while a linked reference points to it is blocked
    const model = store.createAnalyticalModelInstance({
      modelId: "kittel_fmr",
      modelVersion: "1.0.0",
      formulationId: "in_plane_thin_film",
      label: "Kittel (Py)",
    });
    expect(selectActiveAnalyticalModel(store.get())?.modelInstanceId).toBe(model.modelInstanceId);
    store.attachAnalyticalReference(producer.instanceId, {
      referenceId: "ref-1",
      label: "Kittel (Py)",
      bindingMode: "link",
      quantityKind: "f0_scalar",
      targetModelInstanceId: model.modelInstanceId,
      presentation: { visible: true, lineStyle: "dashed" },
      status: "draft",
      applicabilityStatus: "unknown",
      applicabilityReasons: [],
      evaluatedRevision: 0,
    });
    const blockedModel = store.deleteAnalyticalModelInstance(model.modelInstanceId);
    expect(blockedModel.ok).toBe(false);
    if (!blockedModel.ok) {
      expect(blockedModel.consumers.map((c) => c.instanceId)).toContain(producer.instanceId);
    }

    // Detaching reference unblocks model deletion
    store.detachAnalyticalReference(producer.instanceId, "ref-1");
    expect(store.deleteAnalyticalModelInstance(model.modelInstanceId).ok).toBe(true);
  });

  it("handles Carbon #4 mid-run draft edits, late completion staleness, cancel, revert, and document-owner reset", () => {
    const store = createAnalyzeWorkspaceStore();
    store.registerSource(SOURCE_A, { revision: "rev-1" });
    const inst = store.createDraftInstance({
      moduleId: "analysis.fft-spectrum",
      label: "FFT Run",
      sourceId: SOURCE_A.id,
      draftParams: { window: "hann", zeroPadFactor: 2 },
    });

    // Compute #1
    store.beginInstanceCompute(inst.instanceId, {
      attemptId: "att-1",
      operation: "temporal_fft",
    });
    store.markInstanceComputed(inst.instanceId, {
      attemptId: "att-1",
      resultDatasetId: "ds-1",
      views: [],
    });

    // Compute #2 starts, user edits draft mid-run!
    store.patchInstanceDraftParams(inst.instanceId, { window: "blackman" });
    store.beginInstanceCompute(inst.instanceId, {
      attemptId: "att-2",
      operation: "temporal_fft",
    });
    store.patchInstanceDraftParams(inst.instanceId, { window: "rect" });

    // Attempt #2 finishes -> commits blackman snapshot, preserves new "rect" draft, marks stale!
    store.markInstanceComputed(inst.instanceId, {
      attemptId: "att-2",
      resultDatasetId: "ds-2",
      views: [],
    });
    const afterMidRun = store.get().instances[0]!;
    expect(afterMidRun.status).toBe("stale");
    expect(afterMidRun.draftParams.window).toBe("rect");
    expect(afterMidRun.committedParams?.window).toBe("blackman");
    expect(afterMidRun.resultRevision).toBe(2);

    // Revert restores committed snapshot ("blackman") and returns to ready
    store.revertInstance(inst.instanceId);
    const afterRevert = store.get().instances[0]!;
    expect(afterRevert.draftParams.window).toBe("blackman");
    expect(afterRevert.status).toBe("ready");

    // Cancel running attempt restores previous committed state without wiping draft
    store.patchInstanceDraftParams(inst.instanceId, { zeroPadFactor: 8 });
    store.beginInstanceCompute(inst.instanceId, {
      attemptId: "att-3",
      operation: "temporal_fft",
    });
    store.cancelInstanceCompute(inst.instanceId, "att-3");
    const afterCancel = store.get().instances[0]!;
    expect(afterCancel.activeAttempt).toBeNull();
    expect(afterCancel.draftParams.zeroPadFactor).toBe(8);
    expect(afterCancel.status).toBe("stale");

    // Switching document owner clears workspace cleanly & bumps resetGeneration
    const genBefore = store.getResetGeneration();
    store.switchDocumentOwner("project:other");
    expect(store.getResetGeneration()).toBe(genBefore + 1);
    expect(store.get().instances).toHaveLength(0);
    expect(store.get().sources).toHaveLength(0);
    expect(store.get().documentOwnerKey).toBe("project:other");

    // Template instantiation through store works end-to-end
    store.registerSource(SOURCE_B, { revision: "rev-2" });
    const tplRes = store.instantiateTemplate(ANALYZE_STARTER_TEMPLATES[0]!, {
      source: SOURCE_B,
      sourceRevision: "rev-2",
    });
    expect(tplRes.ok).toBe(true);
    if (tplRes.ok) {
      expect(tplRes.instances).toHaveLength(3);
      expect(tplRes.instances.every((i) => i.status === "draft")).toBe(true);
    }
  });
});
