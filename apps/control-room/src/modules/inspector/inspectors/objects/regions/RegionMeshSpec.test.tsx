import { act, type ReactNode } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";

import {
  MESH_CAPABILITIES_RESOURCE_KEY,
  SCENE_RESOURCE_KEY,
} from "@/kernel/resources/geometryLifecycleResources";
import { SESSION_STATUS_RESOURCE_KEY } from "@/kernel/resources/useSessionStatus";
import {
  findElement,
  mountWave4TestElement,
  TestEvent,
} from "../../../panels/model-roots/wave4TestDom.test-support";
import { ObjectRegionMeshInspectorPanel } from "./RegionMeshSpec";

const mocks = vi.hoisted(() => ({
  executeCommand: vi.fn(),
  patchObjectRegion: vi.fn(),
  sceneData: {
    revision: 12,
    study: { discretization: "fem" },
    objects: [
      {
        id: "slab",
        name: "Mini Slab",
        regions: [
          {
            region_id: "inner_core",
            name: "Inner Core",
            realization_policy: "conformal",
            mesh_policy: {
              maximum_element_size: 3e-9,
              minimum_element_size: 1.5e-9,
              transition_distance: 15e-9,
              order: 2,
            },
          },
        ],
      },
    ],
  },
  sessionStatusData: {
    session_id: "sess-1",
    resources: { scene_revision: 12, mesh_revision: 5 },
  },
  capabilitiesData: {
    capabilities: { "mesh.swept.hex": { status: "implemented" } },
  },
  membershipData: {
    boundary_face_indices: [0, 1, 2, 3],
    element_indices: [10, 11, 12],
    freshness: "current",
    mesh_generation_id: "gen-sha256-abcdef0123456789abcdef0123456789",
    mesh_id: "study_domain",
    mesh_part_ids: ["part-core"],
    mesh_revision: 5,
    node_indices: [1, 2, 3, 4, 5],
    owner_object_id: "slab",
    realization: "realized",
    region_id: "inner_core",
    region_membership_revision: 5,
    source: "mesh_parts",
    topology_fingerprint:
      "sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
    warnings: ["Projected boundary approximation"],
  },
}));

vi.mock("@radix-ui/react-tooltip", () => ({
  Provider: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Root: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Trigger: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Portal: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Content: ({ children }: { children?: ReactNode }) => <span>{children}</span>,
}));
vi.mock("@radix-ui/react-hover-card", () => ({
  Root: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Trigger: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Portal: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Content: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
}));
vi.mock("@radix-ui/react-select", () => ({
  Root: ({ children, value }: { children?: ReactNode; value?: string }) => (
    <div data-select-value={value}>{children}</div>
  ),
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
vi.mock("@radix-ui/react-toggle-group", () => ({
  Root: ({
    children,
    onValueChange,
    value,
  }: {
    children?: ReactNode;
    onValueChange?: (val: string) => void;
    value?: string;
  }) => (
    <div
      data-toggle-value={value}
      onClick={(event) => {
        const target = event.target as { getAttribute?: (k: string) => string | null } | null;
        const val = target?.getAttribute?.("data-toggle-item-value");
        if (val) onValueChange?.(val);
      }}
    >
      {children}
    </div>
  ),
  Item: ({ children, value }: { children?: ReactNode; value?: string }) => (
    <button data-toggle-item-value={value} type="button">
      {children}
    </button>
  ),
}));
vi.mock("../../../panels/MeshQualityStatisticsView", () => ({
  MeshQualityStatisticsView: () => <div data-slot="mock-mesh-quality-statistics" />,
}));

vi.mock("@/kernel/KernelContext", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@/kernel/KernelContext")>();
  return {
    ...actual,
    useKernel: () => ({
      api: {
        sessions: { current: { status: vi.fn() } },
        meshing: { capabilities: vi.fn() },
        model: {
          patchObjectRegion: mocks.patchObjectRegion,
        },
      },
      commands: {
        execute: mocks.executeCommand,
        getSessionScopeKey: () => "sess-1",
      },
      selection: { set: vi.fn() },
      resources: { getRevision: () => null, invalidate: vi.fn() },
    }),
  };
});

vi.mock("@/kernel/resources/useSessionStatus", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@/kernel/resources/useSessionStatus")>();
  return {
    ...actual,
    useSessionStatusSelector: (selector: (res: { data: unknown }) => unknown) =>
      selector({ data: mocks.sessionStatusData }),
  };
});

vi.mock("@/kernel/resources/useActiveLaneCapabilities", () => ({
  useActiveLaneCapabilities: () => ({ lane: "fem" }),
}));

vi.mock("@/kernel/resources/useSessionScopedResourceKey", () => ({
  useSessionScopedResourceKey: (key: string) => ({
    resourceKey: `session=sess-1|${key}`,
    sessionIdentity: { requestScopeEpoch: "r1", sessionEpoch: "e1", sessionId: "sess-1" },
  }),
}));

vi.mock("@/kernel/resources/geometryLifecycleResources", async (importOriginal) => {
  const actual =
    await importOriginal<typeof import("@/kernel/resources/geometryLifecycleResources")>();
  return {
    ...actual,
    useSceneResource: () => ({ data: mocks.sceneData, status: "ready", error: null }),
    useMeshCapabilitiesResource: () => ({
      data: mocks.capabilitiesData,
      status: "ready",
      error: null,
    }),
    useMeshRegionMembershipResource: () => ({
      data: mocks.membershipData,
      status: "ready",
      error: null,
    }),
    useMeshBuildCurrent: () => ({
      data: { active_build: null, last_build_error: null, mesh_pipeline_status: [] },
      status: "ready",
      error: null,
    }),
    useMeshRegionQualityResource: () => ({ data: null, status: "idle", error: null }),
  };
});

describe("ObjectRegionMeshInspectorPanel", () => {
  let unmount: (() => void) | null = null;

  afterEach(() => {
    unmount?.();
    unmount = null;
    mocks.executeCommand.mockReset();
    mocks.patchObjectRegion.mockReset();
  });

  it("passes session status, scene, and capabilities resourceData on Build Mesh, truncates topologyFingerprint, and displays realized counts", async () => {
    mocks.executeCommand.mockResolvedValue({ status: "completed" });
    const mounted = mountWave4TestElement(
      <ObjectRegionMeshInspectorPanel
        selection={{
          kind: "object.region.mesh",
          label: "Inner Core Mesh",
          nodeId: "model:object:slab:region:inner_core:mesh",
          objectId: "slab",
          ref: { type: "scene-object", objectId: "slab", regionId: "inner_core" },
        }}
      />,
    );
    unmount = mounted.unmount;

    const lifecycleCard = findElement(
      mounted.host,
      (el) => el.getAttribute("data-slot") === "region-fem-mesh-lifecycle",
    );
    expect(lifecycleCard).not.toBeNull();
    expect(lifecycleCard?.textContent).toContain("current");
    expect(lifecycleCard?.textContent).toContain("3 elements");
    expect(lifecycleCard?.textContent).toContain("5 nodes");
    expect(lifecycleCard?.textContent).toContain("4 boundary faces");

    const fingerprintEl = findElement(
      lifecycleCard!,
      (el) => el.getAttribute("data-slot") === "region-topology-fingerprint",
    );
    expect(fingerprintEl).not.toBeNull();
    expect(fingerprintEl?.textContent).toBe(mocks.membershipData.topology_fingerprint);
    expect(fingerprintEl?.className).toContain("min-w-0");
    expect(fingerprintEl?.className).toContain("truncate");

    const buildButton = findElement(
      lifecycleCard!,
      (el) => el.tagName === "BUTTON" && (el.textContent ?? "").includes("Build Mesh"),
    );
    expect(buildButton).not.toBeNull();

    await act(async () => {
      buildButton!.dispatchEvent(new TestEvent("click", { bubbles: true }));
    });

    expect(mocks.executeCommand).toHaveBeenCalledTimes(1);
    const [cmdId, ctx] = mocks.executeCommand.mock.calls[0]!;
    expect(cmdId).toBe("mesh.build-shared-domain");
    expect(ctx.resourceData?.[SESSION_STATUS_RESOURCE_KEY]).toEqual(mocks.sessionStatusData);
    expect(ctx.resourceData?.[SCENE_RESOURCE_KEY]).toEqual(mocks.sceneData);
    expect(ctx.resourceData?.[MESH_CAPABILITIES_RESOURCE_KEY]).toEqual(mocks.capabilitiesData);
  });

  it("commits dirty region mesh draft, clears dirty state, and passes committed_scene on Apply & Build Mesh (H7)", async () => {
    const committedScene = {
      ...mocks.sceneData,
      revision: 13,
    };
    mocks.patchObjectRegion.mockResolvedValue({
      committed_scene: committedScene,
      new_revision: 13,
      revision: 13,
    });
    mocks.executeCommand.mockResolvedValue({ status: "completed" });

    const mounted = mountWave4TestElement(
      <ObjectRegionMeshInspectorPanel
        selection={{
          kind: "object.region.mesh",
          label: "Inner Core Mesh",
          nodeId: "model:object:slab:region:inner_core:mesh",
          objectId: "slab",
          ref: { type: "scene-object", objectId: "slab", regionId: "inner_core" },
        }}
      />,
    );
    unmount = mounted.unmount;

    // Click the "P1 Linear (1)" segmented option to dirty the staged draft (baseline order is 2)
    const p1Btn = findElement(
      mounted.host,
      (el) =>
        el.tagName === "BUTTON" &&
        (el.textContent ?? "").includes("P1 Linear (1)"),
    );
    expect(p1Btn).not.toBeNull();

    await act(async () => {
      p1Btn!.dispatchEvent(new TestEvent("click", { bubbles: true }));
    });

    const applyAndBuildBtn = findElement(
      mounted.host,
      (el) =>
        el.tagName === "BUTTON" &&
        (el.textContent ?? "").includes("Apply & Build Mesh"),
    );
    expect(applyAndBuildBtn).not.toBeNull();

    await act(async () => {
      applyAndBuildBtn!.dispatchEvent(new TestEvent("click", { bubbles: true }));
    });

    expect(mocks.patchObjectRegion).toHaveBeenCalledTimes(1);
    expect(mocks.executeCommand).toHaveBeenCalledTimes(1);
    const [cmdId, ctx] = mocks.executeCommand.mock.calls[0]!;
    expect(cmdId).toBe("mesh.build-shared-domain");
    expect(ctx.resourceData?.[SCENE_RESOURCE_KEY]).toEqual(committedScene);
  });

  it("labels project mode as Graded (project) and immediately commits Reset to Inherited (MO-5)", async () => {
    mocks.patchObjectRegion.mockResolvedValue({
      committed_scene: { ...mocks.sceneData, revision: 14 },
      new_revision: 14,
      revision: 14,
    });
    const mounted = mountWave4TestElement(
      <ObjectRegionMeshInspectorPanel
        selection={{
          kind: "object.region.mesh",
          label: "Inner Core Mesh",
          nodeId: "model:object:slab:region:inner_core:mesh",
          objectId: "slab",
          ref: { type: "scene-object", objectId: "slab", regionId: "inner_core" },
        }}
      />,
    );
    unmount = mounted.unmount;

    const projectBtn = findElement(
      mounted.host,
      (el) =>
        el.tagName === "BUTTON" &&
        (el.textContent ?? "").includes("Graded (project)"),
      "Graded (project) segmented option",
    );
    expect(projectBtn).not.toBeNull();

    const resetBtn = findElement(
      mounted.host,
      (el) =>
        el.tagName === "BUTTON" &&
        (el.textContent ?? "").includes("Reset to Inherited"),
      "Reset to Inherited button",
    );
    expect(resetBtn).not.toBeNull();

    await act(async () => {
      resetBtn!.dispatchEvent(new TestEvent("click", { bubbles: true }));
    });

    expect(mocks.patchObjectRegion).toHaveBeenCalledTimes(1);
    const [, , patchPayload] = mocks.patchObjectRegion.mock.calls[0]!;
    expect(patchPayload).toMatchObject({
      mesh_policy: null,
      realization_policy: "inherit",
    });
  });
});
