import { act } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vitest";

import { KernelContext } from "@/kernel/KernelContext";
import {
  findElement,
  installSimulationPreparationTestDom,
} from "@/kernel/layout/simulationPreparationTestDom.test-support";
import type { KernelApi } from "@/kernel/types";
import type { AnalysisFieldOverlayState } from "@/kernel/visualization/AnalysisFieldOverlayController";

import {
  ActiveAnalysisOverlayNotice,
  buildModeVisualizationSelectionFromOverlay,
} from "./ActiveAnalysisOverlayNotice";

const SAMPLE_DRIVEN_OVERLAY: AnalysisFieldOverlayState = {
  fieldId: "analysis:frequency-response:field-0001",
  frequencyHz: 12.5e9,
  frequencyIndex: 1,
  label: "Response field · 12.5 GHz",
  provenance: {
    artifactRevision: 9,
    equilibriumId: "eq-1",
    kContextKind: "gamma",
    representation: "complex-vector-xyz",
    resourceRef: "data/fields/analysis:frequency-response:field-0001",
    runId: "run-response-2",
    stageId: "response-stage",
    studyProduct: "driven_response",
  },
  query: {
    component: "full",
    phase_rad: 0,
    scope_kind: "full",
    view: "phase_rotated_real",
  },
  source: "frequency-response",
};

const SAMPLE_EIGEN_OVERLAY: AnalysisFieldOverlayState = {
  fieldId: "analysis:eigen:sample-0001:mode-0002",
  frequencyHz: 14.2e9,
  kPathCoordinateRadPerM: 3e7,
  label: "Mode 2 · 14.20 GHz",
  modeIndex: 2,
  provenance: {
    kContextKind: "k_path",
    representation: "complex-vector-xyz",
    resourceRef: "data/fields/analysis:eigen:sample-0001:mode-0002",
    runId: "run-eigen-b",
    stageId: "eigen-stage",
    studyProduct: "modal_eigen",
  },
  query: {
    component: "full",
    phase_rad: 0,
    scope_kind: "full",
    view: "real",
  },
  sampleIndex: 1,
  source: "eigen-mode",
  wavevectorKf: [0, 0, 3e7],
};

function makeMockKernel(setSelection: ReturnType<typeof vi.fn>): KernelApi {
  return {
    selection: {
      set: setSelection,
    },
  } as unknown as KernelApi;
}

describe("ActiveAnalysisOverlayNotice", () => {
  it("builds a mode-visualization selection ref preserving overlay provenance and wavevector", () => {
    const selection = buildModeVisualizationSelectionFromOverlay(
      "film",
      SAMPLE_EIGEN_OVERLAY,
    );
    expect(selection).toMatchObject({
      kind: "object.mode_visualization",
      label: "Mode 2 · 14.20 GHz",
      nodeId: "model:object:film:visualization:mode-visualization",
      objectId: "film",
      ref: {
        analysisRunId: "run-eigen-b",
        analysisStageId: "eigen-stage",
        fieldId: "analysis:eigen:sample-0001:mode-0002",
        frequencyHz: 14.2e9,
        kContextKind: "k_path",
        kPathCoordinateRadPerM: 3e7,
        kind: "object.mode_visualization",
        modeIndex: 2,
        nodeId: "model:object:film:visualization:mode-visualization",
        objectId: "film",
        representation: "complex-vector-xyz",
        resourceRef: "data/fields/analysis:eigen:sample-0001:mode-0002",
        sampleIndex: 1,
        source: "eigen-mode",
        studyProduct: "modal_eigen",
        type: "mode-visualization",
        view: "real",
        visualizationTargetId:
          "mode:film:eigen-mode:analysis:eigen:sample-0001:mode-0002",
        wavevectorKf: [0, 0, 3e7],
      },
    });
  });

  it("ignores time-domain overlays that have no harmonic mode visualization panel", () => {
    expect(
      buildModeVisualizationSelectionFromOverlay("film", {
        ...SAMPLE_DRIVEN_OVERLAY,
        source: "time-domain-response",
      }),
    ).toBeNull();
  });

  it("renders on object visualization and routes to object.mode_visualization on click", async () => {
    const dom = installSimulationPreparationTestDom();
    const setSelection = vi.fn();
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as Element);

    try {
      await act(async () => {
        root.render(
          <KernelContext.Provider value={makeMockKernel(setSelection)}>
            <ActiveAnalysisOverlayNotice
              ownerId="object.visualization"
              shownAnalysisField={SAMPLE_DRIVEN_OVERLAY}
              target={{ id: "object:film", kind: "object" }}
            />
          </KernelContext.Provider>,
        );
      });

      const button = findElement(
        container,
        (el) =>
          el.getAttribute("data-target-node-id") ===
          "model:object:film:visualization:mode-visualization",
        "Mode phase & animation button",
      );
      expect(button.textContent).toContain("Mode phase & animation");

      await act(async () => {
        button.click();
      });

      expect(setSelection).toHaveBeenCalledTimes(1);
      expect(setSelection).toHaveBeenCalledWith(
        expect.objectContaining({
          kind: "object.mode_visualization",
          nodeId: "model:object:film:visualization:mode-visualization",
          objectId: "film",
          ref: expect.objectContaining({
            fieldId: "analysis:frequency-response:field-0001",
            frequencyIndex: 1,
            source: "frequency-response",
            type: "mode-visualization",
          }),
        }),
        "inspector",
      );
    } finally {
      await act(async () => {
        root.unmount();
      });
      dom.restore();
    }
  });

  it("does not render inside object.mode_visualization or for airbox targets", async () => {
    const dom = installSimulationPreparationTestDom();
    const setSelection = vi.fn();
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as Element);

    try {
      await act(async () => {
        root.render(
          <KernelContext.Provider value={makeMockKernel(setSelection)}>
            <ActiveAnalysisOverlayNotice
              ownerId="object.mode_visualization"
              shownAnalysisField={SAMPLE_DRIVEN_OVERLAY}
              target={{ id: "object:film", kind: "object" }}
            />
            <ActiveAnalysisOverlayNotice
              ownerId="airbox.visualization"
              shownAnalysisField={SAMPLE_DRIVEN_OVERLAY}
              target={{ id: "airbox", kind: "airbox" }}
            />
          </KernelContext.Provider>,
        );
      });
      expect(container.textContent).not.toContain("Active 3D mode overlay");
    } finally {
      await act(async () => {
        root.unmount();
      });
      dom.restore();
    }
  });
});
