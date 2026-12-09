import { describe, expect, it } from "vitest";

import { AnalysisContextStore } from "@/kernel/analysis";
import { fieldVectorResourceKey } from "@/kernel/api/fieldQueryIdentity";
import { parseNativeBlochDispersionPayload } from "@/shared/domain/analysis/blochDispersionLoader";
import type { SelectedFourierMode } from "./dispersionStore";
import {
  buildCanonicalEigenModeFieldRef,
  buildCanonicalBlochModeFieldRef,
  jumpToBlochModeVisualization,
  jumpToFourierModeVisualization,
  syncFourierModeFieldSelection,
} from "./fourierColormap";

const source = {
  kind: "saved-run" as const,
  id: "run:fourier-field",
  runId: "fourier-field",
  folderPath: "/results/fourier-field",
  projectId: "project-fourier-field",
  label: "Fourier field fixture",
  discretization: "fem" as const,
};

const validMode: SelectedFourierMode = {
  modeIndex: 2,
  modeId: "mode-2",
  frequencyGHz: 1.25,
  kCoordRadPerUm: 8,
  peakIntensity: 1,
  fieldAvailable: true,
  kVectorRadPerM: [6e6, 8e6, 0],
};

describe("Fourier spatial field identity", () => {
  it("requires a certified field and exact full wavevector before constructing a field ref", () => {
    expect(buildCanonicalEigenModeFieldRef(
      { ...validMode, fieldAvailable: undefined },
      source,
    )).toBeNull();
    expect(buildCanonicalEigenModeFieldRef(
      { ...validMode, kVectorRadPerM: undefined },
      source,
    )).toBeNull();
    expect(buildCanonicalEigenModeFieldRef(validMode, source)?.kVectorRadPerM).toEqual([6e6, 8e6, 0]);
  });

  it("clears stale field state and reports the missing Fourier field explicitly", () => {
    const context = new AnalysisContextStore({ activeSource: source });
    const existing = buildCanonicalEigenModeFieldRef(validMode, source);
    expect(existing).not.toBeNull();
    context.setActiveResultFieldRef(existing!);

    expect(syncFourierModeFieldSelection(
      { ...validMode, fieldAvailable: undefined },
      context,
    )).toBeNull();
    expect(context.get().activeResultFieldRef).toBeNull();
    expect(context.get().analyticOnlyNoticeMessage).toBe("No saved spatial field for this Fourier mode.");
  });

  it("carries a spectrum-only selection into Eigensolve without a spatial query", () => {
    const context = new AnalysisContextStore({ activeSource: source });
    expect(jumpToFourierModeVisualization(
      { ...validMode, fieldAvailable: false, stageId: "eigen-stage" },
      "eigensolve",
      context,
    )).toBeNull();
    expect(context.get().activeResultFieldRef).toMatchObject({
      sourceId: source.id,
      modeId: validMode.modeId,
      stageId: "eigen-stage",
    });
    expect(context.get().activeResultFieldRef?.quantityId).toBeUndefined();
    expect(context.get().activeModuleId).toBe("analysis.eigensolve");
  });

  it("uses the canonical Bloch field identity and preserves a fieldless Bloch selection", () => {
    const key = fieldVectorResourceKey("m", {
      stage_id: "eigen-stage",
      snapshot_id: "durable-mode-snapshot",
      scope_kind: "full",
      view: "complex",
    });
    const payload = parseNativeBlochDispersionPayload({
      items: [0, 1].map((sample) => ({
        item_id: `mode-${sample}`,
        display_index: 0,
        sample_id: `k-${sample}`,
        sample_index: sample,
        k_vector: [sample * 1e6, 0, 0],
        frequency_hz: 2e9,
        field_ref: sample === 1 ? { status: "ready", resource_key: key, field_revision: "field-rev" } : null,
      })),
    }, null, { runId: source.runId, stageId: "eigen-stage", datasetId: "ds-modal", datasetRevision: "rev-2" });
    expect(payload?.modes).toHaveLength(2);
    expect(buildCanonicalBlochModeFieldRef(payload!.modes[1]!, source)).toMatchObject({
      quantityId: "m",
      snapshotId: "durable-mode-snapshot",
      fieldResourceKey: key,
      fieldRevision: "field-rev",
      datasetId: "ds-modal",
      datasetRevision: "rev-2",
    });

    const context = new AnalysisContextStore({ activeSource: source });
    expect(jumpToBlochModeVisualization(payload!.modes[0]!, "eigensolve", context)).toBeNull();
    expect(context.get().activeResultFieldRef).toMatchObject({ modeId: "mode-0", datasetId: "ds-modal" });
    expect(context.get().activeResultFieldRef?.quantityId).toBeUndefined();
  });
});
