import { act, createElement, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import {
  installSimulationPreparationTestDom,
  type InstalledSimulationPreparationTestDom,
} from "@/kernel/layout/simulationPreparationTestDom.test-support";

const mocks = vi.hoisted(() => ({
  manifestData: null as {
    source_scene_revision?: number | null;
    validated_for_scene_revision?: number | null;
  } | null,
  statusData: {
    capabilities: {
      active_lane: {
        authored: { backend: "fdm", discretization: "fdm" },
        requested: { backend: "fdm", discretization: "fdm" },
        resolved: { discretization: "fdm" },
      },
    },
    domain: {
      discretization: "fdm",
      generation_id: "gen-fdm-2",
      source_scene_revision: 6 as number | null,
    },
    gpu_reservation: null,
    resources: {
      mesh_build_revision: 2,
      mesh_revision: 2,
      scene_revision: 6,
    },
    runtime_bundle_version: "2026-12-06",
    session: { name: "FDM Session" },
    solver: { state: "idle" },
  },
}));

vi.mock("@radix-ui/react-tooltip", () => ({
  Provider: ({ children }: { children: ReactNode }) => children,
  Root: ({ children }: { children: ReactNode }) => children,
  Trigger: ({ children }: { children: ReactNode }) => children,
  Portal: ({ children }: { children: ReactNode }) => children,
  Content: ({ children }: { children: ReactNode }) =>
    createElement("span", { "data-slot": "tooltip-content" }, children),
}));

vi.mock("@radix-ui/react-popover", () => ({
  Anchor: ({ children }: { children: ReactNode }) => children,
  Root: ({ children }: { children: ReactNode }) => children,
  Trigger: ({ children }: { children: ReactNode }) => children,
  Portal: ({ children }: { children: ReactNode }) => children,
  Content: () => null,
}));

vi.mock("@/kernel/KernelContext", () => ({
  useKernel: () => ({
    analysisContext: {
      getState: () => ({
        activeModuleId: "dispersion",
        activeSource: null,
        pinnedCompareSources: [],
      }),
      subscribe: () => () => undefined,
    },
    bus: { emit: vi.fn(), on: () => () => undefined },
    commands: { execute: vi.fn() },
  }),
}));

vi.mock("@/kernel/layout/WorkspaceContentScope", () => ({
  useWorkspaceSessionMode: () => "live-session",
}));

vi.mock("@/kernel/layout/useLayout", () => ({
  useLayoutSelector: (selector: (layout: { activeViewportMainModuleId: string }) => unknown) =>
    selector({ activeViewportMainModuleId: "viewport-3d" }),
}));

vi.mock("@/kernel/analysis", () => ({
  ANALYZE_MODULE_REGISTRY: { getManifest: () => null },
  useAnalysisContextSelector: (
    selector: (state: {
      activeModuleId: string;
      activeSource: null;
      pinnedCompareSources: unknown[];
    }) => unknown,
  ) =>
    selector({
      activeModuleId: "dispersion",
      activeSource: null,
      pinnedCompareSources: [],
    }),
}));

vi.mock("@/kernel/realtime/useRealtimeConnection", () => ({
  useRealtimeConnection: () => ({ disrupted: false, status: "connected" }),
}));

vi.mock("@/kernel/resources/useSessionStatus", () => ({
  useSessionStatusSelector: (selector: (status: { data: typeof mocks.statusData; status: "ready" }) => unknown) =>
    selector({ data: mocks.statusData, status: "ready" }),
}));

vi.mock("@/kernel/resources/geometryLifecycleResources", () => ({
  useMeshBuildCurrent: () => ({ data: null, status: "idle" }),
  useMeshSharedDomainManifestResource: () => ({
    data: mocks.manifestData,
    status: mocks.manifestData ? "ready" : "idle",
  }),
}));

vi.mock("@/kernel/resources/studyRuntimeResources", () => ({
  useCommandQueueResource: () => ({ data: null, status: "ready" }),
  useCurrentRunResource: () => ({ data: null, status: "ready" }),
  useSolverStatusResource: () => ({ data: null, status: "ready" }),
}));

vi.mock("@/kernel/runtime/useAwaitingComputeCommand", () => ({
  useAwaitingComputeCommand: () => ({
    disabledReason: null,
    pending: false,
    run: vi.fn(),
    title: "",
  }),
}));

vi.mock("./SimulationPreparationStatusEntry", () => ({
  SimulationPreparationStatusEntry: () => null,
}));

import StatusBarModule from "./StatusBarModule";

describe("StatusBarModule FDM domain provenance", () => {
  let dom: InstalledSimulationPreparationTestDom;
  let container: ReturnType<InstalledSimulationPreparationTestDom["document"]["createElement"]>;
  let root: ReturnType<typeof createRoot>;

  beforeEach(() => {
    dom = installSimulationPreparationTestDom();
    container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    root = createRoot(container as unknown as Element);
    mocks.manifestData = null;
    mocks.statusData.capabilities.active_lane = {
      authored: { backend: "fdm", discretization: "fdm" },
      requested: { backend: "fdm", discretization: "fdm" },
      resolved: { discretization: "fdm" },
    };
    mocks.statusData.domain.discretization = "fdm";
    mocks.statusData.domain.source_scene_revision = 6;
    mocks.statusData.resources.scene_revision = 6;
    mocks.statusData.resources.mesh_revision = 2;
    mocks.statusData.resources.mesh_build_revision = 2;
  });

  afterEach(async () => {
    await act(async () => {
      root.unmount();
    });
    dom.restore();
  });

  it("renders current provenance from domain.source_scene_revision in FDM sessions instead of provenance unknown", async () => {
    await act(async () => {
      root.render(createElement(StatusBarModule));
    });

    expect(container.textContent).toContain("Mesh rev 2 | build rev 2 | current");
    expect(container.textContent).not.toContain("provenance unknown");
  });

  it("renders stale provenance when scene_revision advances past FDM domain.source_scene_revision", async () => {
    mocks.statusData.domain.source_scene_revision = 6;
    mocks.statusData.resources.scene_revision = 7;

    await act(async () => {
      root.render(createElement(StatusBarModule));
    });

    expect(container.textContent).toContain("Mesh rev 2 | scene rev 7 | stale");
    expect(container.textContent).not.toContain("provenance unknown");
  });

  it("uses manifest.validated_for_scene_revision on FEM sessions so GPU->CPU device switch keeps StatusBar Mesh ready (H5)", async () => {
    mocks.statusData.capabilities.active_lane = {
      authored: { backend: "fem", discretization: "fem" },
      requested: { backend: "fem", discretization: "fem" },
      resolved: { discretization: "fem" },
    };
    mocks.statusData.domain.discretization = "fem";
    mocks.statusData.domain.source_scene_revision = 28;
    mocks.statusData.resources.scene_revision = 29;
    mocks.statusData.resources.mesh_revision = 12;
    mocks.statusData.resources.mesh_build_revision = 15;
    mocks.manifestData = {
      source_scene_revision: 28,
      validated_for_scene_revision: 29,
    };

    await act(async () => {
      root.render(createElement(StatusBarModule));
    });

    expect(container.textContent).toContain("Mesh rev 12 | build rev 15 | current");
    expect(container.textContent).not.toContain("Mesh stale");
    expect(container.textContent?.toLowerCase()).not.toContain("unknown");
  });
});
