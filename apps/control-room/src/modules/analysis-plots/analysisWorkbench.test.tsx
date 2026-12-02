import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vitest";

import {
  CORE_ANALYZE_MODULE_MANIFESTS,
  createAnalysisContextStore,
  createAnalyzeModuleRegistry,
  type AnalyzeModuleId,
  type AnalyzeModulePlugin,
} from "@/kernel/analysis";
import {
  findElements,
  installSimulationPreparationTestDom,
} from "@/kernel/layout/simulationPreparationTestDom.test-support";
import type { KernelApi } from "@/kernel/types";

const controllerMocks = vi.hoisted(() => ({
  activeSurface: "dynamics",
  activeSubview: "dynamics.time-traces",
  dynamicStructureFactorEnabled: [] as boolean[],
}));

vi.mock("@/kernel/resources/spinWaveResources", () => ({
  useDynamicStructureFactorResource: (enabled = true) => {
    controllerMocks.dynamicStructureFactorEnabled.push(enabled);
    return { data: null, status: "idle" };
  },
  useSpinWaveGammaResource: () => ({ data: null, status: "idle" }),
}));
vi.mock("@/kernel/selection/useSelection", () => ({
  useSelectionSelector: () => null,
}));
vi.mock("@/kernel/workspace/useAnalysisWorkspace", () => ({
  useAnalysisWorkspaceSelector: (selector: (state: Record<string, unknown>) => unknown) =>
    selector({
      activeSurface: controllerMocks.activeSurface,
      hasChartState: false,
      selectedDatasetRef: null,
      selectedSeriesIds: [],
      sourceChartId: null,
      xAxisId: null,
    }),
}));
vi.mock("@/kernel/workspace/useAnalysisViewPreferencesHydration", () => ({
  useAnalysisViewPreferencesHydration: () => ({
    isHydrated: false,
    preferences: {
      activeSurface: controllerMocks.activeSurface,
      activeSubviews: {
        comparison: "comparison.sources",
        dispersion: controllerMocks.activeSubview,
        dynamics: controllerMocks.activeSubview,
        hysteresis: "hysteresis.loop",
        "resonance-fmr": "resonance.eigenmodes",
      },
      descriptorPreferences: {},
      selectedDatasetRef: null,
    },
    setActiveSubview: vi.fn(),
    setActiveSurface: vi.fn(),
    setDescriptorPreference: vi.fn(),
    setSelectedDatasetRef: vi.fn(),
  }),
}));
vi.mock("./hooks/useAnalysisDatasetData", () => ({
  useAnalysisDatasetData: () => ({
    rows: { status: "idle" },
    tableList: { data: null },
    unsupportedReason: null,
    visibleRevision: null,
    visibleTable: null,
  }),
}));
vi.mock("./hooks/useAnalysisFrequencyData", () => ({
  useAnalysisFrequencyData: () => ({
    frequencyDomainComparisonModel: undefined,
    frequencyDomainDispersionModel: { points: [] },
    frequencyDomainPresentation: { kind: "empty", revision: null },
    frequencyDomainResponseModel: { points: [] },
    frequencyDomainRoute: { mode: undefined },
    frequencyDomainSeries: [],
    frequencyDomainSpectrumModel: { points: [] },
    frequencyDomainStatus: "idle",
    frequencyDomainTitle: "Frequency domain",
    frequencyDomainUnavailableReason: null,
  }),
}));
vi.mock("@/shared/ui/Resizable", () => {
  const Container = ({
    children,
    className,
    id,
  }: {
    children?: ReactNode;
    className?: string;
    id?: string;
  }) => (
    <div className={className} id={id}>
      {children}
    </div>
  );
  return {
    ResizablePanelGroup: Container,
    ResizablePanel: Container,
    ResizableHandle: () => <div data-testid="resize-handle" />,
  };
});

import { AnalysisPlotsView } from "./AnalysisPlotsView";
import { resultProjectionSelectionFromLegacyPoint } from "./AnalysisPlotsView.model";
import { useAnalysisPlotsController } from "./useAnalysisPlotsController";

function makeTestManifest(id: AnalyzeModuleId) {
  const base = CORE_ANALYZE_MODULE_MANIFESTS.find((m) => m.id === id)!;
  const plugin: AnalyzeModulePlugin = {
    id: base.id,
    label: base.label,
    icon: base.icon,
    order: base.order,
    acceptsSources: base.acceptsSources,
    acceptsDatasetKinds: base.acceptsDatasetKinds,
    supportsBatchFolder: base.supportsBatchFolder,
    spatialCapabilities: base.spatialCapabilities,
    CenterWorkspace: ({ moduleId, splitMode, viewSurface }) => (
      <div
        data-plugin-id={moduleId}
        data-plugin-split={splitMode}
        data-plugin-surface={viewSurface}
      >
        {base.label} MainView
      </div>
    ),
    LeftPanel: () => <div />,
    RightToolPanels: [],
    commands: [],
  };
  return {
    ...base,
    load: async () => ({ default: plugin }),
  };
}

describe("Analysis workbench", () => {
  it("maps legacy FFT/DSF clicks to the canonical result point identity", () => {
    expect(
      resultProjectionSelectionFromLegacyPoint({
        itemId: "legacy:dsf:2:4",
        itemKind: "dsf_point",
        ordinal: 204,
        sampleId: "dsf-sample-0000",
      }),
    ).toEqual({
      branchId: null,
      itemId: "legacy:dsf:2:4",
      itemKind: "dsf_point",
      ordinal: 204,
      sampleId: "dsf-sample-0000",
    });
  });

  it("enables DSF only for the dynamics S(k,f) subview", async () => {
    function Probe() {
      useAnalysisPlotsController({} as KernelApi);
      return null;
    }

    const dom = installSimulationPreparationTestDom();
    const container = dom.document.createElement("div");
    const root = createRoot(container as unknown as Element);
    try {
      controllerMocks.dynamicStructureFactorEnabled.length = 0;
      controllerMocks.activeSurface = "dynamics";
      controllerMocks.activeSubview = "dynamics.s-k-f";
      await act(async () => root.render(<Probe />));
      expect(controllerMocks.dynamicStructureFactorEnabled.at(-1)).toBe(true);

      controllerMocks.activeSubview = "dynamics.temporal-fft";
      await act(async () => root.render(<Probe />));
      expect(controllerMocks.dynamicStructureFactorEnabled.at(-1)).toBe(false);

      controllerMocks.activeSurface = "dispersion";
      controllerMocks.activeSubview = "dispersion.modal";
      await act(async () => root.render(<Probe />));
      expect(controllerMocks.dynamicStructureFactorEnabled.at(-1)).toBe(false);
    } finally {
      await act(async () => root.unmount());
      dom.restore();
      controllerMocks.activeSurface = "dynamics";
      controllerMocks.activeSubview = "dynamics.time-traces";
    }
  });

  it("delegates active Analyze modules and split modes through AnalyzeStudioHost", async () => {
    const store = createAnalysisContextStore({
      activeModuleId: "analysis.dispersion",
      activeSource: {
        kind: "saved-run",
        id: "saved-run:sw-1",
        runId: "sw-1",
        label: "Spin-Wave Sweep",
      },
      splitMode: "solo",
      viewSurface: "charts",
    });
    const registry = createAnalyzeModuleRegistry([
      makeTestManifest("analysis.dispersion"),
      makeTestManifest("analysis.resonance"),
    ]);
    await Promise.all([
      registry.loadPlugin("analysis.dispersion"),
      registry.loadPlugin("analysis.resonance"),
    ]);

    const dom = installSimulationPreparationTestDom();
    const container = dom.document.createElement("div");
    const root = createRoot(container as unknown as Element);
    try {
      await act(async () => {
        root.render(
          <AnalysisPlotsView
            kernel={{} as KernelApi}
            registry={registry}
            store={store}
          />,
        );
      });
      const rendered = findElements(
        container,
        (el) => el.getAttribute("data-plugin-id") === "analysis.dispersion",
      );
      expect(rendered).toHaveLength(1);
      expect(rendered[0]?.getAttribute("data-plugin-split")).toBe("solo");

      await act(async () => {
        store.setActiveModuleId("analysis.resonance");
        store.setSplitMode("split-2d");
      });
      const fmrRendered = findElements(
        container,
        (el) => el.getAttribute("data-plugin-id") === "analysis.resonance",
      );
      expect(fmrRendered).toHaveLength(1);
      expect(fmrRendered[0]?.getAttribute("data-plugin-split")).toBe("split-2d");
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });
});
