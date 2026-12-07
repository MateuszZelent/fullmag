import { act, createElement, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vitest";

import { installSimulationPreparationTestDom } from "@/kernel/layout/simulationPreparationTestDom.test-support";
import { BoundaryFacesRootInspectorSpecPanel, validBoundsSpans } from "./BoundaryFaceSpecs";

const mockResources = vi.hoisted(() => ({
  domainMeta: { bounds: { min: [0, 0, 0], max: [0, 0, 0] } } as Record<string, unknown> | null,
  manifest: null as Record<string, unknown> | null,
  policyConfig: null as Record<string, unknown> | null,
  scene: {
    revision: 1,
    study: { demag_realization: "auto" },
  } as Record<string, unknown>,
}));

vi.mock("@radix-ui/react-tooltip", () => ({
  Provider: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Root: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Trigger: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Portal: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Content: ({ children }: { children?: ReactNode }) => <span>{children}</span>,
}));
vi.mock("@radix-ui/react-dropdown-menu", () => ({
  Root: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Trigger: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Portal: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Group: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Sub: ({ children }: { children?: ReactNode }) => <>{children}</>,
  SubTrigger: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  SubContent: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  Content: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  Item: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  CheckboxItem: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  RadioGroup: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  RadioItem: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  ItemIndicator: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Label: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  Separator: () => <hr />,
}));
vi.mock("@radix-ui/react-select", () => ({
  Root: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  Trigger: ({ children }: { children?: ReactNode }) => <button type="button">{children}</button>,
  Value: ({ children, placeholder }: { children?: ReactNode; placeholder?: string }) => (
    <span>{children ?? placeholder}</span>
  ),
  Icon: ({ children }: { children?: ReactNode }) => <span>{children}</span>,
  Portal: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Content: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  Viewport: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  Group: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  Label: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  Item: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  ItemText: ({ children }: { children?: ReactNode }) => <span>{children}</span>,
  ItemIndicator: ({ children }: { children?: ReactNode }) => <span>{children}</span>,
  ScrollUpButton: () => null,
  ScrollDownButton: () => null,
  Separator: () => <hr />,
}));
vi.mock("@radix-ui/react-tabs", () => ({
  Root: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  List: ({ children }: { children?: ReactNode }) => <div role="tablist">{children}</div>,
  Trigger: ({ children }: { children?: ReactNode }) => (
    <button role="tab" type="button">
      {children}
    </button>
  ),
  Content: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
}));

vi.mock("@/kernel/KernelContext", () => ({
  useKernel: () => ({
    api: { resourceCacheScope: "boundary-test" },
    resources: { invalidate: vi.fn() },
    selection: { set: vi.fn() },
  }),
}));

vi.mock("@/kernel/resources/useSessionStatus", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/kernel/resources/useSessionStatus")>()),
  useSessionResourceIdentity: () => ({
    requestScopeEpoch: "r1",
    sessionEpoch: "e1",
    sessionId: "sess-1",
  }),
}));

vi.mock("@/kernel/resources/geometryLifecycleResources", () => ({
  SCENE_RESOURCE_KEY: "/v2/sessions/current/model/scene",
  useDomainMetaResource: () => ({
    data: mockResources.domainMeta,
    status: "ready",
  }),
  useMeshSharedDomainManifestResource: () => ({
    data: mockResources.manifest,
    status: mockResources.manifest ? "ready" : "idle",
  }),
  useSceneResource: () => ({
    data: mockResources.scene,
    refetch: vi.fn(),
    status: "ready",
  }),
  useUniverseMeshPolicyResource: () => ({
    data: mockResources.policyConfig ? { config: mockResources.policyConfig } : null,
    status: "ready",
  }),
}));

vi.mock("../../panels/airbox/airboxInspectorRuntimeStatus", () => ({
  matchesAirboxTopologyIdentity: () => false,
  resolveAirboxInspectorAuthoringLane: () => "fem",
  resolveAirboxInspectorLane: () => "fem",
  shouldLoadAirboxMeshManifest: () => false,
  useAirboxInspectorRuntimeStatus: () => null,
}));

vi.mock("../../panels/airbox/airboxSpecShared", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../panels/airbox/airboxSpecShared")>()),
  useSafeAirboxTargetVisualization: () => ({
    hasOverrides: false,
    patchAirboxVisualization: vi.fn(),
    resetAirboxVisualization: vi.fn(),
    settings: { boundsVisible: false, visible: true, wireframeVisible: false },
  }),
}));

describe("BoundaryFacesRootInspectorSpecPanel degenerate bounds handling (Bug #10e)", () => {
  it("validBoundsSpans rejects degenerate zero-extent, negative, or non-finite bounds", () => {
    expect(validBoundsSpans([0, 0, 0], [0, 0, 0])).toBeNull();
    expect(validBoundsSpans([0, 0, 0], [1e-6, 0, 1e-6])).toBeNull();
    expect(validBoundsSpans([1e-6, 0, 0], [0, 1e-6, 1e-6])).toBeNull();
    expect(validBoundsSpans([0, 0, 0], [Number.NaN, 1e-6, 1e-6])).toBeNull();
    expect(validBoundsSpans([-1e-6, -2e-6, -5e-7], [1e-6, 2e-6, 5e-7])).toEqual([
      2e-6,
      4e-6,
      1e-6,
    ]);
  });

  it("renders 'Pending bounds' and 'Configured' instead of placeholder '6e-12 µm²' when domain bounds are [0,0,0]..[0,0,0]", async () => {
    mockResources.domainMeta = { bounds: { min: [0, 0, 0], max: [0, 0, 0] } };
    mockResources.manifest = null;
    mockResources.policyConfig = null;

    const dom = installSimulationPreparationTestDom();
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as Element);

    try {
      await act(async () => {
        root.render(
          createElement(BoundaryFacesRootInspectorSpecPanel, {
            selection: {
              kind: "boundary-faces.root",
              label: "Boundary Faces",
              moduleSource: "explorer",
              nodeId: "model:boundary-faces",
              objectId: null,
              ref: null,
            },
          }),
        );
      });

      const text = container.textContent ?? "";
      expect(text).not.toContain("6e-12 µm²");
      expect(text).not.toContain("1e-12 µm²");
      expect(text).toContain("Pending bounds");
      expect(text).toContain("Configured");

      // Falling through to valid policyRes.config.size computes real patch areas.
      mockResources.policyConfig = { size: [2e-6, 1e-6, 0.5e-6] };
      await act(async () => {
        root.render(
          createElement(BoundaryFacesRootInspectorSpecPanel, {
            selection: {
              kind: "boundary-faces.root",
              label: "Boundary Faces",
              moduleSource: "explorer",
              nodeId: "model:boundary-faces",
              objectId: null,
              ref: null,
            },
          }),
        );
      });

      const fallbackText = container.textContent ?? "";
      // Total area = 2*(2*1 + 2*0.5 + 1*0.5) = 7 µm²
      expect(fallbackText).toContain("7 µm²");
      expect(fallbackText).not.toContain("6e-12 µm²");
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });
});
