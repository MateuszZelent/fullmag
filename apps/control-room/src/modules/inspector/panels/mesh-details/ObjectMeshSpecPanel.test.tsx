import { act, useImperativeHandle, useLayoutEffect } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";

import {
  MODEL_GEOMETRY_DIAGNOSTICS_PATH,
  MODEL_GEOMETRY_VALIDATION_PATH,
} from "@/kernel/api/apiPaths";
import {
  MESH_CAPABILITIES_RESOURCE_KEY,
  SCENE_RESOURCE_KEY,
} from "@/kernel/resources/geometryLifecycleResources";
import { SESSION_STATUS_RESOURCE_KEY } from "@/kernel/resources/useSessionStatus";
import {
  findElement,
  mountWave4TestElement,
  TestEvent,
} from "../model-roots/wave4TestDom.test-support";
import { useInspectorSpecController } from "../../template/useInspectorSpecController";
import { ObjectMeshInspectorSpecPanel, type ObjectMeshSpecDraft } from "./ObjectMeshSpecPanel";
import type { SpecInspectorHostProps } from "./SpecInspectorHost";

const mocks = vi.hoisted(() => ({
  executeCommand: vi.fn(),
  replaceObjectPolicy: vi.fn(),
  invalidate: vi.fn(),
  capturedSpec: null as unknown,
  capturedBaseline: null as Record<string, unknown> | null,
  capturedOnAfterFieldChange: null as
    | ((
        key: string,
        value: unknown,
        helpers: { draft: Record<string, unknown>; patchDraft: (p: Record<string, unknown>) => void },
      ) => void)
    | null,
  policyData: {
    object_id: "slab",
    revision: 3,
    config: { maximum_element_size: 12e-9 },
    effective_config: { maximum_element_size: 12e-9 },
  },
  sceneData: {
    revision: 10,
    study: { discretization: "fem" },
    objects: [
      {
        id: "slab",
        name: "Mini Slab",
        role: "magnet",
        geometry: { geometry_kind: "Box" },
      },
    ],
  },
  capabilitiesData: {
    revision: 1,
    mesh_capabilities: {
      "mesh.topology.mixed_p1": { status: "implemented" },
      "mesh.swept.prism": { status: "implemented" },
      "mesh.transition.pyramid_tet": { status: "implemented" },
      "mesh.exact_layer_count": { status: "implemented", supported_layer_counts: [1, 2, 3] },
      "mesh.swept.hex": { status: "implemented", supported_layer_counts: [1, 2, 3] },
    },
  },
  sessionStatusData: {
    session_id: "s1",
    domain: { discretization: "fem" },
    resources: { scene_revision: 10, mesh_revision: 3 },
  },
}));

vi.mock("@/kernel/KernelContext", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@/kernel/KernelContext")>();
  return {
    ...actual,
    useKernel: () => ({
      api: {
        meshing: { replaceObjectPolicy: mocks.replaceObjectPolicy },
        resourceCacheScope: "test-scope",
      },
      bus: { on: () => () => undefined, emit: vi.fn() },
      commands: { execute: mocks.executeCommand },
      resources: { invalidate: mocks.invalidate, getRevision: () => null },
      selection: { set: vi.fn() },
    }),
  };
});

vi.mock("@/kernel/resources/useSessionStatus", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@/kernel/resources/useSessionStatus")>();
  return {
    ...actual,
    useSessionResourceIdentity: () => ({ sessionId: "s1", sessionEpoch: "e1", requestScopeEpoch: "r1" }),
    useSessionStatusSelector: (selector: (s: { data: unknown }) => unknown) =>
      selector({ data: mocks.sessionStatusData }),
  };
});

vi.mock("@/kernel/resources/geometryLifecycleResources", async (importOriginal) => {
  const actual =
    await importOriginal<typeof import("@/kernel/resources/geometryLifecycleResources")>();
  return {
    ...actual,
    useSceneResource: () => ({ data: mocks.sceneData, status: "ready", error: null }),
    useObjectMeshPolicyResource: () => ({ data: mocks.policyData, status: "ready", error: null, refetch: vi.fn() }),
    useObjectMeshQualityResource: () => ({ data: null, status: "idle", error: null }),
    useObjectMeshReportResource: () => ({ data: null, status: "idle", error: null }),
    useObjectMeshSizeFieldResource: () => ({ data: null, status: "idle", error: null }),
    useObjectTopologyResource: () => ({ data: null, status: "idle", error: null }),
    useMeshCapabilitiesResource: () => ({ data: mocks.capabilitiesData, status: "ready", error: null }),
    useMeshBuildHistoryResource: () => ({ data: null, status: "idle", error: null }),
    useMeshSharedDomainManifestResource: () => ({ data: null, status: "idle", error: null }),
    useDomainMetaResource: () => ({ data: null, status: "idle", error: null }),
    useFdmRegionMembershipResource: () => ({ data: null, status: "idle", error: null }),
    useFdmRegionMembershipBinaryResource: () => ({ data: null, status: "idle", error: null }),
  };
});

vi.mock("./AutomaticMeshPreparationControl", () => ({
  AutomaticMeshPreparationControl: () => <div data-slot="mock-automesh" />,
}));

vi.mock("./SpecInspectorHost", () => ({
  SpecInspectorHost: ({
    spec, baseline, selection, applyRef, onAfterFieldChange, onControllerReady, onDraftDirtyChange,
  }: SpecInspectorHostProps<ObjectMeshSpecDraft>) => {
    const controller = useInspectorSpecController(spec, selection, baseline);
    const { patchDraft } = controller;
    useImperativeHandle(applyRef, () => controller.requestApply, [controller.requestApply]);
    useLayoutEffect(() => {
      patchDraft({ maximumElementSize: 8e-9 });
    }, [patchDraft]);
    useLayoutEffect(() => {
      onControllerReady?.(controller);
    }, [controller, onControllerReady]);
    useLayoutEffect(() => {
      onDraftDirtyChange?.(controller.dirty);
    }, [controller.dirty, onDraftDirtyChange]);
    mocks.capturedSpec = spec;
    mocks.capturedBaseline = baseline;
    mocks.capturedOnAfterFieldChange = onAfterFieldChange as typeof mocks.capturedOnAfterFieldChange;
    const policySection = spec.sections.find((section) => section.id === "policy-mode");
    const notices = spec.notices?.(controller.draft) ?? [];
    return (
      <div data-testid="object-mesh-spec-host">
        {controller.applyError && <div role="alert">{controller.applyError}</div>}
        {notices.map((n) => (
          <div key={n.id} data-notice-tone={n.tone}>{n.text}</div>
        ))}
        <div data-slot="policy-footer">
          {policySection?.footer?.({ draft: controller.draft, baseline: controller.baseline } as never)}
        </div>
      </div>
    );
  },
}));

describe("ObjectMeshInspectorSpecPanel", () => {
  let unmount: (() => void) | null = null;

  afterEach(() => {
    unmount?.();
    unmount = null;
    mocks.executeCommand.mockReset();
    mocks.replaceObjectPolicy.mockReset();
    mocks.invalidate.mockReset();
  });

  it("exposes all 5 mesh strategies and swept controls, applies the draft and passes object_id + capabilities on Build Domain from Selection, and defaults ObjectCoreRelaxation geometryName", async () => {
    mocks.replaceObjectPolicy.mockResolvedValue({ object_id: "slab", revision: 4, config: {} });
    mocks.executeCommand.mockResolvedValue({ status: "completed" });

    const mounted = mountWave4TestElement(
      <ObjectMeshInspectorSpecPanel
        selection={{
          kind: "object.mesh",
          label: "Mini Slab Mesh",
          nodeId: "model:object:slab:mesh",
          objectId: "slab",
          ref: { type: "scene-object", objectId: "slab" },
        }}
      />,
    );
    unmount = mounted.unmount;

    const spec = mocks.capturedSpec as {
      sections: Array<{
        id: string;
        rows: Array<{
          key?: string;
          disabledReason?: (draft: Record<string, unknown>) => string | null;
          showWhen?: (draft: Record<string, unknown>) => boolean;
          options?: Array<{ value: string; disabledReason?: string }>;
        }>;
      }>;
    };
    const sweepSection = spec.sections.find((s) => s.id === "sweep-strategy");
    const strategyRow = sweepSection?.rows.find((r) => r.key === "meshStrategy");
    expect(strategyRow?.options?.map((o) => o.value)).toEqual([
      "",
      "free_tetrahedral",
      "thin_film_tetrahedral",
      "swept_prism",
      "swept_hex",
    ]);
    const transitionRows =
      sweepSection?.rows.filter((r) => r.key === "transitionPolicy") ?? [];
    const prismTransition = transitionRows.find((r) =>
      r.showWhen?.({ meshStrategy: "swept_prism" }),
    );
    const hexTransition = transitionRows.find((r) =>
      r.showWhen?.({ meshStrategy: "swept_hex" }),
    );
    expect(prismTransition?.options?.map((o) => o.value)).toEqual([
      "pyramid_to_tetrahedra",
      "pure_prism",
    ]);
    expect(hexTransition?.options?.map((o) => o.value)).toEqual([
      "pure_hex",
      "pyramid_to_tetrahedra",
    ]);
    const sweepFaceRow = sweepSection?.rows.find((r) => r.key === "sweepFaceMeshing");
    expect(
      sweepFaceRow?.disabledReason?.({
        policyMode: "custom",
        meshStrategy: "swept_prism",
      }),
    ).toMatch(/triangular|prism6/i);
    expect(
      sweepFaceRow?.disabledReason?.({
        policyMode: "custom",
        meshStrategy: "swept_hex",
      }),
    ).toMatch(/quadrilateral|hex8/i);
    const distRow = sweepSection?.rows.find((r) => r.key === "throughThicknessDistribution");
    expect(
      distRow?.disabledReason?.({
        policyMode: "custom",
        meshStrategy: "swept_prism",
      }),
    ).toMatch(/fixed/i);
    expect(
      distRow?.disabledReason?.({
        policyMode: "custom",
        meshStrategy: "swept_hex",
      }),
    ).toBeNull();
    const exactLayerRow = sweepSection?.rows.find((r) => r.key === "exactLayerCount");
    expect(
      exactLayerRow?.disabledReason?.({
        policyMode: "custom",
        meshStrategy: "swept_prism",
      }),
    ).toMatch(/exact layer/i);
    expect(
      exactLayerRow?.disabledReason?.({
        policyMode: "custom",
        meshStrategy: "swept_hex",
      }),
    ).toMatch(/exact layer/i);
    expect(sweepSection?.rows.some((r) => r.key === "sweepDirection")).toBe(true);
    expect(sweepSection?.rows.some((r) => r.key === "throughThicknessDistribution")).toBe(true);
    expect(sweepSection?.rows.some((r) => r.key === "throughThicknessElementRatio")).toBe(true);
    expect(sweepSection?.rows.some((r) => r.key === "throughThicknessSymmetric")).toBe(true);
    expect(sweepSection?.rows.some((r) => r.key === "exactLayerCount")).toBe(true);

    const buildObjBtn = findElement(
      mounted.host,
      (el) => el.tagName === "BUTTON" && (el.textContent ?? "").includes("Apply & Build Domain from Selection"),
    );
    expect(buildObjBtn).not.toBeNull();

    await act(async () => {
      buildObjBtn!.dispatchEvent(new TestEvent("click", { bubbles: true }));
    });

    expect(mocks.replaceObjectPolicy).toHaveBeenCalledTimes(1);
    expect(mocks.invalidate).toHaveBeenCalledWith(MODEL_GEOMETRY_VALIDATION_PATH, 4);
    expect(mocks.invalidate).toHaveBeenCalledWith(MODEL_GEOMETRY_DIAGNOSTICS_PATH, 4);
    expect(mocks.executeCommand).toHaveBeenCalledTimes(1);
    const [cmdId, ctx] = mocks.executeCommand.mock.calls[0]!;
    expect(cmdId).toBe("mesh.build-selected");
    expect(ctx.input).toMatchObject({ object_id: "slab" });
    expect(ctx.resourceData?.[SESSION_STATUS_RESOURCE_KEY]).toEqual(mocks.sessionStatusData);
    expect(ctx.resourceData?.[SCENE_RESOURCE_KEY]).toEqual(mocks.sceneData);
    expect(ctx.resourceData?.[MESH_CAPABILITIES_RESOURCE_KEY]).toEqual(mocks.capabilitiesData);

    // Enabling ObjectCoreRelaxation auto-defaults geometryName to objectId and samplingSurface
    const patchDraft = vi.fn();
    mocks.capturedOnAfterFieldChange?.("coreRelaxationEnabled", true, {
      draft: {
        ...(mocks.capturedBaseline ?? {}),
        policyMode: "custom",
        present: true,
        configText: "{}",
        coreRelaxationEnabled: true,
        coreRelaxationGeometryName: "",
        coreRelaxationSamplingSurface: "",
        coreRelaxationSamplingEdge: "",
      },
      patchDraft,
    });
    expect(patchDraft).toHaveBeenCalledWith(
      expect.objectContaining({
        coreRelaxationGeometryName: "slab",
        coreRelaxationSamplingSurface: "12",
      }),
    );
  });

  it("surfaces policy validation errors and blocks the build command", async () => {
    mocks.replaceObjectPolicy.mockRejectedValue(new Error("Surface sampling is required."));
    const mounted = mountWave4TestElement(
      <ObjectMeshInspectorSpecPanel
        selection={{
          kind: "object.mesh",
          label: "Mini Slab Mesh",
          nodeId: "model:object:slab:mesh",
          objectId: "slab",
          ref: { type: "scene-object", objectId: "slab" },
        }}
      />,
    );
    unmount = mounted.unmount;

    const buildObjBtn = findElement(
      mounted.host,
      (el) => el.tagName === "BUTTON" && (el.textContent ?? "").includes("Apply & Build Domain from Selection"),
    );
    await act(async () => {
      buildObjBtn!.dispatchEvent(new TestEvent("click", { bubbles: true }));
    });

    expect(mocks.replaceObjectPolicy).toHaveBeenCalledTimes(1);
    expect(mounted.host.textContent).toContain("Surface sampling is required.");
    expect(mocks.executeCommand).not.toHaveBeenCalled();
  });
});
