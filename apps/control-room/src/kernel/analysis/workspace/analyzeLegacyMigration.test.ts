import { describe, expect, it } from "vitest";

import type { PostprocessingDefinition } from "@/kernel/api/apiTypes";
import type { AnalysisSidecarDocument } from "@/shared/domain/analysis/trajectoryPostprocessingApi";

import {
  WORKSPACE_LOCAL_RECORDS_STORAGE_PREFIX,
  type StorageLike,
} from "../analysisPersistenceAdapter";
import type { SavedAnalysisRecord } from "../analysisContextTypes";

import {
  collectWorkspaceDeduplicationContext,
  executeAtomicV2Migration,
  extractSceneV1Envelopes,
  extractSidecarV1Envelopes,
  extractWorkspaceLocalV1Envelopes,
  previewLegacyMigrationEnvelopes,
  rollbackV2MigrationToLegacyV1,
  type LegacyV1RecoveryBackup,
} from "./analyzeLegacyMigration";
import type { AnalyzeWorkspaceState } from "./analyzeWorkspaceTypes";

function makeMemoryStorage(): StorageLike {
  const map = new Map<string, string>();
  return {
    getItem: (k) => map.get(k) ?? null,
    setItem: (k, v) => map.set(k, v),
    removeItem: (k) => map.delete(k),
  };
}

describe("analyzeLegacyMigration (Stage 4 non-destructive migration & rollback)", () => {
  it("maps every legacy postprocess-recipe operation to its Spec 36 §4 successor across scene v1, sidecar v1, and workspace-local", () => {
    const sceneDefs: PostprocessingDefinition[] = [
      {
        definition_id: "scene-fft",
        revision: 2,
        module_id: "analysis.postprocess",
        module_version: "1.0.0",
        definition_schema: "analysis.postprocess.postprocess_recipe.v1",
        node_kind: "analysis.postprocess.postprocess_recipe",
        label: "Legacy Temporal FFT",
        data_ref: {
          run_id: "run-1",
          dataset_id: "traj-1",
          dataset_revision: "rev-42",
          branch_id: "b-0",
        },
        settings: {
          operation: "temporal_fft",
          window: "hann",
          __record_kind: "postprocess-recipe",
        },
      },
      {
        definition_id: "scene-disp",
        revision: 2,
        module_id: "analysis.postprocess",
        module_version: "1.0.0",
        definition_schema: "analysis.postprocess.postprocess_recipe.v1",
        node_kind: "analysis.postprocess.postprocess_recipe",
        label: "Legacy Dispersion 1D",
        data_ref: {
          run_id: "run-1",
          dataset_id: "traj-1",
          dataset_revision: "rev-42",
        },
        settings: { operation: "dispersion_1d" },
      },
    ];

    const sceneEnvelopes = extractSceneV1Envelopes(sceneDefs);
    const scenePreview = previewLegacyMigrationEnvelopes("scene-v1", sceneEnvelopes);
    expect(scenePreview.migratedInstances.map((i) => [i.instanceId, i.moduleId])).toEqual([
      ["scene-fft", "analysis.fft-spectrum"],
      ["scene-disp", "analysis.space-time-fft"],
    ]);
    expect(scenePreview.migratedInstances[0]?.inputBindings[0]).toMatchObject({
      kind: "source_dataset",
      runId: "run-1",
      datasetId: "traj-1",
      datasetRevision: "rev-42",
      branchId: "b-0",
    });

    const sidecarDoc: AnalysisSidecarDocument = {
      schema_version: "1",
      records: [
        {
          record_id: "sidecar-stft",
          kind: "postprocess-recipe",
          source_id: "src-1",
          module_id: "analysis.postprocess",
          label: "Legacy STFT",
          schema_version: "1",
          payload: { operation: "stft", hop_samples: 32 },
          updated_at_iso: "2026-12-30T00:00:00Z",
        },
        {
          record_id: "sidecar-core",
          kind: "postprocess-recipe",
          source_id: "src-1",
          module_id: "analysis.postprocess",
          label: "Legacy Core Track",
          schema_version: "1",
          payload: { operation: "core_tracking" },
          updated_at_iso: "2026-12-30T00:00:00Z",
        },
        {
          record_id: "sidecar-mfm",
          kind: "postprocess-recipe",
          source_id: "src-1",
          module_id: "analysis.postprocess",
          label: "Legacy MFM",
          schema_version: "1",
          payload: { operation: "mfm_lift_scan", lift_height_m: 40e-9 },
          updated_at_iso: "2026-12-30T00:00:00Z",
        },
        {
          record_id: "sidecar-sweep",
          kind: "postprocess-recipe",
          source_id: "src-1",
          module_id: "analysis.postprocess",
          label: "Legacy Batch Sweep",
          schema_version: "1",
          payload: { operation: "folder_sweep" },
          updated_at_iso: "2026-12-30T00:00:00Z",
        },
      ],
    };

    const sidecarPreview = previewLegacyMigrationEnvelopes(
      "sidecar-v1",
      extractSidecarV1Envelopes(sidecarDoc),
    );
    expect(sidecarPreview.migratedInstances.map((i) => [i.instanceId, i.moduleId])).toEqual([
      ["sidecar-stft", "analysis.stft"],
      ["sidecar-core", "analysis.core-tracking"],
      ["sidecar-mfm", "analysis.mfm-lift-scan"],
      ["sidecar-sweep", "analysis.sweep-map"],
    ]);
    // Bare source_id without confirmed revision becomes an unbound draft requiring verification
    expect(sidecarPreview.migratedInstances[0]?.inputBindings).toEqual([]);
    expect(sidecarPreview.instanceNotices["sidecar-stft"]?.requiresRevisionVerification).toBe(true);

    // Workspace-local detection & migration
    const storage = makeMemoryStorage();
    const localRecs: SavedAnalysisRecord[] = [
      {
        recordId: "local-pin-1",
        kind: "pinned-view",
        sourceId: "src-local",
        moduleId: "analysis.eigensolve",
        label: "Pinned Eigenmode #3",
        schemaVersion: "1",
        payload: {
          view_kind: "eigen-mode-slice",
          data_ref: {
            run_id: "run-eig",
            dataset_id: "eig-1",
            dataset_revision: "rev-9",
            mode_id: "mode-3",
            branch_id: "branch-a",
          },
        },
        updatedAtIso: "2026-12-30T00:00:00Z",
      },
      {
        recordId: "local-ref-explicit",
        kind: "reference-overlay",
        sourceId: "",
        moduleId: "analysis.resonance",
        label: "Explicit Kittel Ref",
        schemaVersion: "1",
        payload: {
          model_id: "kittel_fmr",
          model_version: "1.0.0",
          formulation_id: "in_plane_film",
          parameters_si: { Ms: 8.6e5, gamma: 28e9 },
        },
        updatedAtIso: "2026-12-30T00:00:00Z",
      },
      {
        recordId: "local-ref-missing-params",
        kind: "reference-overlay",
        sourceId: "",
        moduleId: "analysis.resonance",
        label: "Broken Hidden-Default Ref",
        schemaVersion: "1",
        payload: {
          model_id: "kittel_fmr",
        },
        updatedAtIso: "2026-12-30T00:00:00Z",
      },
    ];
    storage.setItem(
      `${WORKSPACE_LOCAL_RECORDS_STORAGE_PREFIX}${encodeURIComponent("src-local")}`,
      JSON.stringify(localRecs),
    );

    const localPreview = previewLegacyMigrationEnvelopes(
      "workspace-local",
      extractWorkspaceLocalV1Envelopes("src-local", storage),
    );
    expect(localPreview.migratedInstances).toHaveLength(1);
    expect(localPreview.migratedInstances[0]?.views[0]).toMatchObject({
      kind: "eigen-mode-slice",
      modeId: "mode-3",
      branchId: "branch-a",
      outputRevision: "rev-9",
      requiresCompute: false,
    });
    expect(localPreview.migratedModels).toHaveLength(1);
    expect(localPreview.migratedModels[0]?.draftParams).toEqual({ Ms: 8.6e5, gamma: 28e9 });
    // Incomplete reference-overlay NEVER invents hidden defaults
    expect(localPreview.readOnlyPreservedRecords).toHaveLength(1);
    expect(localPreview.readOnlyPreservedRecords[0]?.reasonCode).toBe(
      "incomplete_reference_config_no_hidden_defaults",
    );
  });

  it("is strictly idempotent on second import (0 duplicates) and handles missing files, unknown modules, unconfirmed revision '1', and conflicts", () => {
    const sidecar: AnalysisSidecarDocument = {
      schema_version: "1",
      records: [
        {
          record_id: "rec-ok",
          kind: "postprocess-recipe",
          source_id: "src-present",
          module_id: "analysis.postprocess",
          label: "FFT Ok",
          schema_version: "1",
          data_ref: {
            run_id: "run-1",
            dataset_id: "ds-1",
            dataset_revision: "rev-7",
          },
          payload: { operation: "temporal_fft" },
          updated_at_iso: "2026-12-30T00:00:00Z",
        },
        {
          record_id: "rec-missing-file",
          kind: "postprocess-recipe",
          source_id: "src-gone",
          module_id: "analysis.postprocess",
          label: "Missing File FFT",
          schema_version: "1",
          payload: {
            operation: "temporal_fft",
            source_path: "/data/deleted_run.zarr",
          },
          updated_at_iso: "2026-12-30T00:00:00Z",
        },
        {
          record_id: "rec-unknown-mod",
          kind: "postprocess-recipe",
          source_id: "src-present",
          module_id: "analysis.future-quantum-solver",
          label: "Unknown Module",
          schema_version: "9",
          payload: { operation: "future_op" },
          updated_at_iso: "2026-12-30T00:00:00Z",
        },
        {
          record_id: "rec-unconfirmed-rev-1",
          kind: "postprocess-recipe",
          source_id: "src-present",
          module_id: "analysis.postprocess",
          label: "Default Rev 1",
          schema_version: "1",
          data_ref: {
            run_id: "run-1",
            dataset_id: "ds-1",
            dataset_revision: "1",
          },
          payload: { operation: "stft" },
          updated_at_iso: "2026-12-30T00:00:00Z",
        },
      ],
    };

    const envelopes = extractSidecarV1Envelopes(sidecar);
    const first = previewLegacyMigrationEnvelopes("sidecar-v1", envelopes, {
      availableFilePaths: new Set(["/data/existing_run.zarr"]),
      availableSourceIds: new Set(["src-present"]),
    });

    expect(first.migratedInstances.map((i) => i.instanceId)).toEqual([
      "rec-ok",
      "rec-missing-file",
      "rec-unconfirmed-rev-1",
    ]);
    expect(first.instanceNotices["rec-missing-file"]?.rebindRequired).toBe(true);
    expect(first.instanceNotices["rec-missing-file"]?.rebindPrompt).toContain(
      "/data/deleted_run.zarr",
    );
    expect(first.instanceNotices["rec-unconfirmed-rev-1"]?.requiresRevisionVerification).toBe(true);
    expect(
      first.migratedInstances.find((i) => i.instanceId === "rec-unconfirmed-rev-1")?.inputBindings,
    ).toEqual([]);
    expect(first.readOnlyPreservedRecords).toHaveLength(1);
    expect(first.readOnlyPreservedRecords[0]?.recordId).toBe("rec-unknown-mod");
    expect(first.readOnlyPreservedRecords[0]?.exportedJson).toContain("future-quantum-solver");

    // Second import creates ZERO duplicates and preserves IDs & counts
    const workspaceAfterFirst: AnalyzeWorkspaceState = {
      sources: [],
      sourceRevisions: {},
      folders: [],
      analyticalModels: first.migratedModels,
      instances: first.migratedInstances,
      selection: { kind: "none" },
      searchQuery: "",
    };
    const dedupCtx = collectWorkspaceDeduplicationContext(
      workspaceAfterFirst,
      first.instanceNotices,
    );
    const second = previewLegacyMigrationEnvelopes("sidecar-v1", envelopes, {
      ...dedupCtx,
      availableFilePaths: new Set(["/data/existing_run.zarr"]),
      availableSourceIds: new Set(["src-present"]),
    });
    expect(second.migratedInstances).toHaveLength(0);
    expect(second.migratedModels).toHaveLength(0);
    expect(second.skippedDuplicateIds).toEqual([
      "rec-ok",
      "rec-missing-file",
      "rec-unconfirmed-rev-1",
    ]);
  });

  it("preserves untouched v1 original on interrupted write and rolls back safely without flattening multi-input v2 documents", async () => {
    const originalV1Sidecar: AnalysisSidecarDocument = {
      schema_version: "1",
      records: [
        {
          record_id: "legacy-1",
          kind: "postprocess-recipe",
          source_id: "src-1",
          module_id: "analysis.postprocess",
          label: "Original FFT",
          schema_version: "1",
          payload: { operation: "temporal_fft" },
          updated_at_iso: "2026-12-30T00:00:00Z",
        },
      ],
    };

    const multiInputState: AnalyzeWorkspaceState = {
      sources: [],
      sourceRevisions: {},
      folders: [],
      analyticalModels: [],
      instances: [
        {
          instanceId: "cmp-1",
          moduleId: "analysis.comparison",
          label: "Multi-Input Comparison",
          folderId: null,
          sortOrder: 0,
          sourceId: null,
          sourceRevision: null,
          inputBindings: [
            { kind: "source_dataset", runId: "r1", datasetId: "d1", datasetRevision: "rev-1" },
            { kind: "source_dataset", runId: "r2", datasetId: "d2", datasetRevision: "rev-2" },
          ],
          targetScope: { kind: "entire_domain" },
          draftParams: {},
          committedParams: null,
          committedSnapshot: null,
          activeAttempt: null,
          computeRevision: 0,
          status: "draft",
          staleReason: null,
          resultDatasetId: null,
          resultRevision: 0,
          views: [],
          activeViewId: null,
          analyticalRefs: [],
          presentation: {},
          lastError: null,
          createdAtIso: "2026-12-30T00:00:00Z",
          updatedAtIso: "2026-12-30T00:00:00Z",
        },
      ],
      selection: { kind: "none" },
      searchQuery: "",
    };

    // 1. Simulate interrupted write
    let persistedOnDisk: AnalysisSidecarDocument = originalV1Sidecar;
    let savedBackup: LegacyV1RecoveryBackup | null = null;
    const interrupted = await executeAtomicV2Migration({
      sourceKind: "sidecar-v1",
      originalV1Document: originalV1Sidecar,
      targetWorkspaceState: multiInputState,
      writeRecoveryBackup: (b) => {
        savedBackup = b;
      },
      writeV2Document: () => {
        throw new Error("ENOSPC: interrupted write");
      },
    });
    expect(interrupted.status).toBe("interrupted_original_preserved");
    expect(persistedOnDisk).toEqual(originalV1Sidecar);
    expect(savedBackup).not.toBeNull();

    // 2. Simulate successful write followed by rollback
    const committed = await executeAtomicV2Migration({
      sourceKind: "sidecar-v1",
      originalV1Document: originalV1Sidecar,
      targetWorkspaceState: multiInputState,
      writeRecoveryBackup: (b) => {
        savedBackup = b;
      },
      writeV2Document: (doc) => {
        persistedOnDisk = doc;
      },
    });
    expect(committed.status).toBe("committed");
    expect(committed.v2Document?.schema_version).toBe("2");

    const rollback = rollbackV2MigrationToLegacyV1({
      currentV2Document: committed.v2Document!,
      recoveryBackup: committed.backup,
    });
    expect(rollback.mode).toBe("restored_v1_backup");
    expect(rollback.flattened).toBe(false);
    expect(rollback.restoredV1Payload).toEqual(originalV1Sidecar);
    expect(rollback.preservedV2DiagnosticArtifact.hasMultiInputOrV2OnlyFeatures).toBe(true);
    expect(rollback.preservedV2DiagnosticArtifact.serializedV2Json).toContain("cmp-1");

    // 3. v2-only document without v1 backup NEVER flattens
    const v2OnlyRollback = rollbackV2MigrationToLegacyV1({
      currentV2Document: committed.v2Document!,
      recoveryBackup: null,
    });
    expect(v2OnlyRollback.mode).toBe("v2_only_export_required");
    expect(v2OnlyRollback.flattened).toBe(false);
    expect(v2OnlyRollback.restoredV1Payload).toBeNull();
  });
});
