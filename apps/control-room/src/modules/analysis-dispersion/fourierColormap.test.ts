import { describe, expect, it } from "vitest";

import { AnalysisContextStore } from "@/kernel/analysis";
import type { SelectedFourierMode } from "./dispersionStore";
import {
  buildCanonicalEigenModeFieldRef,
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

  it("can open Eigensolve for a spectrum-only mode without fabricating a field ref", () => {
    const context = new AnalysisContextStore({ activeSource: source });
    expect(jumpToFourierModeVisualization(
      { ...validMode, fieldAvailable: false },
      "eigensolve",
      context,
    )).toBeNull();
    expect(context.get().activeResultFieldRef).toBeNull();
    expect(context.get().activeModuleId).toBe("analysis.eigensolve");
    expect(context.get().analyticOnlyNoticeMessage).toBe("No saved spatial field for this Fourier mode.");
  });
});
