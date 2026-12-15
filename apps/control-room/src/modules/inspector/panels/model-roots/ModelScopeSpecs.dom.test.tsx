import { act, type ReactNode } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { Selection } from "@/kernel/selection/selectionTypes";

import {
  findElement,
  findElements,
  mountWave4TestElement,
  TestEvent,
} from "./wave4TestDom.test-support";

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
  Item: ({ children, onSelect }: { children?: ReactNode; onSelect?: () => void }) => (
    <button type="button" onClick={() => onSelect?.()}>
      {children}
    </button>
  ),
  CheckboxItem: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  RadioGroup: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  RadioItem: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  ItemIndicator: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Label: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  Separator: () => <hr />,
}));
vi.mock("@radix-ui/react-context-menu", () => ({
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
vi.mock("@radix-ui/react-dialog", () => ({
  Root: ({ children, open }: { children?: ReactNode; open?: boolean }) =>
    open ? <div>{children}</div> : null,
  Trigger: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Portal: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Overlay: () => <div />,
  Content: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  Title: ({ children }: { children?: ReactNode }) => <h2>{children}</h2>,
  Description: ({ children }: { children?: ReactNode }) => <p>{children}</p>,
  Close: ({ children }: { children?: ReactNode }) => <>{children}</>,
}));
vi.mock("@radix-ui/react-alert-dialog", () => ({
  Root: ({ children, open }: { children?: ReactNode; open?: boolean }) =>
    open ? <div>{children}</div> : null,
  Trigger: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Portal: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Overlay: () => <div />,
  Content: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  Title: ({ children }: { children?: ReactNode }) => <h2>{children}</h2>,
  Description: ({ children }: { children?: ReactNode }) => <p>{children}</p>,
  Action: ({ children, onClick }: { children?: ReactNode; onClick?: () => void }) => (
    <button type="button" onClick={onClick}>
      {children}
    </button>
  ),
  Cancel: ({ children }: { children?: ReactNode }) => <button type="button">{children}</button>,
}));
vi.mock("@radix-ui/react-select", () => ({
  Root: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  Trigger: ({ children }: { children?: ReactNode }) => <button type="button">{children}</button>,
  Value: ({ placeholder }: { placeholder?: string }) => <span>{placeholder}</span>,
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

const mocks = vi.hoisted(() => ({
  sceneData: {
    revision: 7,
    study: { name: "Spin-Wave Waveguide", description: "Dispersion test", demag_enabled: true },
    universe: { id: "universe", name: "Universe", size: [1e-6, 500e-9, 100e-9] },
    materials: [{ id: "py", name: "Permalloy", properties: { Ms: 8e5, Aex: 13e-12, alpha: 0.008 } }],
    couplings: [
      {
        id: "cpl-rkky",
        name: "RKKY Spacer",
        kind: "rkky",
        enabled: true,
        endpoint_a: { kind: "object", object_id: "strip-a" },
        endpoint_b: { kind: "object", object_id: "strip-b" },
        j_rkky: -1.2e-3,
      },
    ],
    objects: [
      {
        id: "strip-a",
        name: "Strip A",
        role: "magnet",
        visible: true,
        material_ref: "py",
        geometry: { geometry_kind: "Box", geometry_params: { size: [500e-9, 100e-9, 10e-9] } },
        regions: [{ region_id: "edge", name: "Edge" }],
      },
    ],
  },
  readinessChecks: [
    { id: "mesh-missing", status: "warning", category: "mesh", message: "Mesh build recommended." },
  ],
  airboxRuntimeStatus: null as {
    authoring: { method: "fdm" | "fem" | null; state: string; reason?: string };
    runtimeLane?: "fdm" | "fem" | "unresolved";
  } | null,
  setSelection: vi.fn(),
  executeCommand: vi.fn(),
  openBottomPanel: vi.fn(),
  patchStudy: vi.fn().mockResolvedValue({}),
  patchCoupling: vi.fn().mockResolvedValue({ committed_scene: {}, scene_revision: 8 }),
  replaceFieldDrive: vi.fn().mockResolvedValue({ committed_scene: {}, scene_revision: 8 }),
  replaceMaskFieldDrive: vi.fn().mockResolvedValue({ committed_scene: {}, scene_revision: 8 }),
  commitTransaction: vi.fn().mockResolvedValue({ committed_scene: { revision: 8 }, scene_revision: 8 }),
  createMaterial: vi.fn().mockResolvedValue({ committed_scene: { revision: 8 }, scene_revision: 8 }),
  physicsGraphModules: [
    {
      id: "orphan-drive",
      kind: "regional_field_drive",
      applies_to: [{ kind: "object", object_id: "deleted-obj" }],
    },
  ] as Record<string, unknown>[],
  sceneSessionScopeKey: null as string | null,
  invalidate: vi.fn(),
  publishCommittedSceneResource: vi.fn(),
}));

vi.mock("@/kernel/KernelContext", () => ({
  useKernel: () => ({
    api: {
      resourceCacheScope: "model-scope-client",
      model: {
        patchStudy: mocks.patchStudy,
        commitTransaction: mocks.commitTransaction,
        createMaterial: mocks.createMaterial,
        patchObject: vi.fn().mockResolvedValue({ revision: 8 }),
        createCoupling: vi.fn().mockResolvedValue({ committed_scene: {}, scene_revision: 8 }),
        patchCoupling: mocks.patchCoupling,
        deleteCoupling: vi.fn().mockResolvedValue({ committed_scene: {}, scene_revision: 8 }),
        replaceFieldDrive: mocks.replaceFieldDrive,
        deleteFieldDrive: vi.fn().mockResolvedValue({ committed_scene: {}, scene_revision: 8 }),
        replaceMaskFieldDrive: mocks.replaceMaskFieldDrive,
        deleteMaskFieldDrive: vi.fn().mockResolvedValue({ committed_scene: {}, scene_revision: 8 }),
        authoringScript: vi.fn().mockResolvedValue({ script: "# test" }),
        frozenSpins: {
          create: vi.fn().mockResolvedValue({}),
          patch: vi.fn().mockResolvedValue({}),
        },
      },
    },
    commands: {
      execute: mocks.executeCommand,
      getSessionScopeKey: () => "session-1",
    },
    layout: {
      get: () => ({ activeViewportMainModuleId: "viewport-3d" }),
      openBottomPanel: mocks.openBottomPanel,
      setPanelVisible: vi.fn(),
    },
    resources: {
      invalidate: mocks.invalidate,
      setOptimisticData: vi.fn(),
    },
    selection: {
      set: mocks.setSelection,
    },
  }),
}));

vi.mock("../airbox/airboxInspectorRuntimeStatus", () => ({
  useAirboxInspectorRuntimeStatus: () => mocks.airboxRuntimeStatus,
  resolveAirboxInspectorAuthoringLane: (
    _sel: unknown,
    st: typeof mocks.airboxRuntimeStatus,
  ) => st?.authoring.method ?? "unresolved",
  resolveAirboxInspectorLane: (
    _sel: unknown,
    st: typeof mocks.airboxRuntimeStatus,
  ) => st?.runtimeLane ?? (st?.authoring.method ?? "unresolved"),
}));

vi.mock("@/kernel/resources/geometryLifecycleResources", () => ({
  MESH_SUMMARY_RESOURCE_KEY: "mesh-summary",
  publishCommittedSceneResource: mocks.publishCommittedSceneResource,
  useSceneResource: () => ({
    data: mocks.sceneData,
    status: "ready",
    error: null,
    ...(mocks.sceneSessionScopeKey ? { sessionScopeKey: mocks.sceneSessionScopeKey } : {}),
  }),
  useMeshSummaryResource: () => ({ data: null, status: "ready", error: null }),
  useModelCouplingsResource: () => ({ data: { items: mocks.sceneData.couplings }, status: "ready" }),
}));

vi.mock("@/kernel/resources/studyRuntimeResources", () => ({
  useModelReadinessResource: () => ({
    data: { checks: mocks.readinessChecks },
    status: "ready",
  }),
}));

vi.mock("@/kernel/resources/useActiveLaneCapabilities", () => ({
  useActiveLaneCapabilities: () => ({ lane: "fdm" }),
}));

vi.mock("@/kernel/resources/planarMonitorResources", () => ({
  usePlanarMonitorsResource: () => ({ data: { monitors: [] }, status: "ready" }),
}));

vi.mock("@/kernel/resources/frozenSpinsResources", () => ({
  useFrozenSpinsCollectionResource: () => ({ data: { definitions: [] }, status: "ready" }),
}));

vi.mock("@/kernel/resources/physicsGraphResources", () => ({
  PHYSICS_GRAPH_RESOURCE_KEY: "model.physics-graph",
  usePhysicsGraphResource: () => ({
    data: {
      schema_version: "physics_graph.v1",
      modules: mocks.physicsGraphModules,
      edges: [],
    },
    status: "ready",
  }),
}));

vi.mock("@/kernel/resources/fieldDriveResources", () => ({
  useFieldDrivesResource: () => ({
    data: {
      items: [
        {
          id: "rf-1",
          name: "Sinc Excitation",
          enabled: true,
          waveform: { kind: "sinc_pulse" },
          target: { kind: "global" },
        },
      ],
    },
    status: "ready",
  }),
}));

vi.mock("@/kernel/resources/maskAntennaResources", () => ({
  useMaskFieldDrivesResource: () => ({ data: { items: [] }, status: "ready" }),
}));

vi.mock("@/kernel/layout/MaterialLibraryDialog", () => ({
  MaterialLibraryDialog: () => null,
}));

import {
  CrossObjectPhysicsScopeInspectorPanel,
  DefinitionsRootInspectorPanel,
  FieldDrivesInspectorPanel,
  GlobalPhysicsScopeInspectorPanel,
  ObjectsRootInspectorPanel,
  PhysicsCouplingsInspectorPanel,
  SessionRootInspectorPanel,
  UniverseRootInspectorPanel,
  UnresolvedPhysicsScopeInspectorPanel,
} from "../../inspectors/definitions";

function makeSelection(kind: Selection["kind"], nodeId: string, label: string): Selection {
  return {
    kind,
    label,
    moduleSource: "explorer",
    nodeId,
    objectId: null,
    ref: null,
  };
}

describe("ModelScopeSpecs (Task 13)", () => {
  let mounted: ReturnType<typeof mountWave4TestElement> | null = null;

  afterEach(() => {
    mounted?.unmount();
    mounted = null;
    mocks.setSelection.mockClear();
    mocks.commitTransaction.mockClear();
    mocks.createMaterial.mockClear();
    mocks.sceneSessionScopeKey = null;
    mocks.publishCommittedSceneResource.mockClear();
  });

  it("renders SessionRootInspectorPanel on InspectorTemplate without 'unknown' facts and jumps to child branches", () => {
    mounted = mountWave4TestElement(
      <SessionRootInspectorPanel
        selection={makeSelection("session.root", "model:session", "Session Model")}
      />,
    );

    expect(
      findElement(mounted.host, (el) => el.getAttribute("data-slot") === "inspector-root"),
    ).not.toBeNull();
    expect(mounted.host.textContent).toContain("Spin-Wave Waveguide");
    expect(mounted.host.textContent).toContain("FDM");
    expect(mounted.host.textContent).not.toMatch(/\bunknown\b/i);

    const openObjectsBtn = findElement(
      mounted.host,
      (el) => el.tagName === "BUTTON" && el.getAttribute("aria-label") === "Open Objects",
    );
    expect(openObjectsBtn).not.toBeNull();
    act(() => {
      openObjectsBtn?.dispatchEvent(new TestEvent("click", { bubbles: true }));
    });
    expect(mocks.setSelection).toHaveBeenCalledWith(
      expect.objectContaining({ kind: "objects.root", nodeId: "model:objects" }),
      "inspector",
    );
  });

  it("renders UniverseRootInspectorPanel without embedding AirboxMeshParametersPanel and fits universe bounds", async () => {
    mounted = mountWave4TestElement(
      <UniverseRootInspectorPanel
        selection={makeSelection("universe.root", "model:universe", "Universe")}
      />,
    );

    expect(mounted.host.textContent).toContain("Magnetic bounding box (AABB)");
    expect(mounted.host.textContent).toContain("Airbox");
    expect(mounted.host.textContent).toContain("Boundary Faces");
    expect(findElements(mounted.host, (el) => el.tagName === "SELECT")).toHaveLength(0);

    const fitButton = findElement(
      mounted.host,
      (el) =>
        el.tagName === "BUTTON" && Boolean(el.textContent?.includes("Fit Airbox to All Objects")),
    );
    expect(fitButton).not.toBeNull();
    await act(async () => {
      fitButton?.dispatchEvent(new TestEvent("click", { bubbles: true }));
    });
    expect(mocks.commitTransaction).toHaveBeenCalledWith(
      expect.objectContaining({ kind: "patch_universe" }),
    );
  });

  it("renders ObjectsRoot, DefinitionsRoot, GlobalPhysics, CrossObject, Couplings, FieldDrives, and Unresolved scopes cleanly", () => {
    mounted = mountWave4TestElement(
      <ObjectsRootInspectorPanel
        selection={makeSelection("objects.root", "model:objects", "Objects")}
      />,
    );

    const elements = [
      <ObjectsRootInspectorPanel
        key="objects"
        selection={makeSelection("objects.root", "model:objects", "Objects")}
      />,
      <DefinitionsRootInspectorPanel
        key="defs"
        selection={makeSelection("definitions.root", "model:definitions", "Definitions")}
      />,
      <GlobalPhysicsScopeInspectorPanel
        key="global"
        selection={makeSelection("physics.scope.global", "model:physics:global", "Global Physics")}
      />,
      <CrossObjectPhysicsScopeInspectorPanel
        key="cross"
        selection={makeSelection(
          "physics.scope.cross-object",
          "model:physics:cross-object",
          "Cross-object Interfaces",
        )}
      />,
      <PhysicsCouplingsInspectorPanel
        key="couplings"
        selection={makeSelection("physics.couplings", "model:physics:couplings", "Couplings")}
      />,
      <FieldDrivesInspectorPanel
        key="drives"
        selection={makeSelection(
          "physics.field-drives",
          "model:physics:field-drives",
          "Field Drives",
        )}
      />,
      <UnresolvedPhysicsScopeInspectorPanel
        key="unresolved"
        selection={makeSelection(
          "physics.scope.unresolved",
          "model:physics:unresolved",
          "Unresolved Physics",
        )}
      />,
    ];

    for (const element of elements) {
      mounted.rerender(element);
      expect(
        findElement(mounted.host, (el) => el.getAttribute("data-slot") === "inspector-root"),
      ).not.toBeNull();
      expect(findElements(mounted.host, (el) => el.tagName === "SELECT")).toHaveLength(0);
      expect(mounted.host.textContent).not.toMatch(/\bunknown\b/i);
      expect(mounted.host.textContent).not.toMatch(/\bunavailable\b/i);
    }

    expect(mounted.host.textContent).toContain("deleted-obj");
  });

  it("publishes a newly created session material to the client-scoped scene cache", async () => {
    mocks.sceneSessionScopeKey = "session-1";
    mounted = mountWave4TestElement(
      <DefinitionsRootInspectorPanel
        selection={makeSelection("definitions.root", "model:definitions", "Definitions")}
      />,
    );

    const createMaterial = findElement(
      mounted.host,
      (el) => el.tagName === "BUTTON" && el.textContent?.includes("New Custom Material"),
    );
    await act(async () => {
      createMaterial?.dispatchEvent(new TestEvent("click", { bubbles: true }));
    });

    expect(mocks.createMaterial).toHaveBeenCalledWith(
      expect.stringMatching(/^custom-material-/),
      "Custom Material 2",
      { Ms: 8.0e5, Aex: 13e-12, alpha: 0.008 },
      [],
      { baseRevision: 7, sessionScopeKey: "session-1" },
    );
    expect(mocks.publishCommittedSceneResource).toHaveBeenCalledWith(
      expect.anything(),
      expect.objectContaining({ revision: 8 }),
      8,
      undefined,
      true,
      "session-1",
      "model-scope-client",
    );
  });

  it("restores Universe method availability actions, canonical global study keys, coupling_kind, starter waveform hints, and clean unresolved rebind", async () => {
    mocks.airboxRuntimeStatus = {
      authoring: { method: null, state: "missing", reason: "Choose an explicit method." },
      runtimeLane: "unresolved",
    };

    mounted = mountWave4TestElement(
      <UniverseRootInspectorPanel
        selection={makeSelection("universe.root", "model:universe", "Universe")}
      />,
    );

    const newProblemBtn = findElement(
      mounted.host,
      (el) =>
        el.tagName === "BUTTON" &&
        Boolean(el.textContent?.includes("Choose method in New Problem")),
    );
    const diagBtn = findElement(
      mounted.host,
      (el) => el.tagName === "BUTTON" && Boolean(el.textContent?.includes("Open diagnostics")),
    );
    expect(newProblemBtn).not.toBeNull();
    expect(diagBtn).not.toBeNull();

    act(() => {
      newProblemBtn?.dispatchEvent(new TestEvent("click", { bubbles: true }));
      diagBtn?.dispatchEvent(new TestEvent("click", { bubbles: true }));
    });
    expect(mocks.executeCommand).toHaveBeenCalledWith(
      "workspace.new-problem",
      expect.anything(),
    );
    expect(mocks.openBottomPanel).toHaveBeenCalledWith("diagnostics");
    mocks.airboxRuntimeStatus = null;

    // FieldDrives starter waveform hints
    mounted.rerender(
      <FieldDrivesInspectorPanel
        selection={makeSelection(
          "physics.field-drives",
          "model:physics:field-drives",
          "Field Drives",
        )}
      />,
    );
    for (const [btnLabel, expectedSuffix] of [
      ["Sinc Pulse", "sinc_pulse"],
      ["Harmonic RF", "sinusoidal"],
      ["Gaussian Pulse", "gaussian_pulse"],
    ] as const) {
      mocks.setSelection.mockClear();
      const btn = findElement(
        mounted.host,
        (el) => el.tagName === "BUTTON" && Boolean(el.textContent?.includes(btnLabel)),
      );
      expect(btn).not.toBeNull();
      act(() => {
        btn?.dispatchEvent(new TestEvent("click", { bubbles: true }));
      });
      expect(mocks.setSelection).toHaveBeenCalledWith(
        expect.objectContaining({
          kind: "physics.field-drive",
          nodeId: `model:physics:field-drives:draft:regional:${expectedSuffix}`,
        }),
        "inspector",
      );
    }

    // Couplings `coupling_kind` reading
    const prevCouplings = mocks.sceneData.couplings;
    mocks.sceneData.couplings = [
      {
        id: "cpl-il",
        name: "SAF Bilayer",
        coupling_kind: "interlayer_exchange",
        enabled: true,
        source: { kind: "object", object: "strip-a" },
        target: { kind: "object", object: "strip-b" },
        parameters: { kind: "interlayer_exchange", j1: -1.5e-3, j2: -0.3e-3 },
      } as unknown as (typeof prevCouplings)[number],
    ];
    mounted.rerender(
      <PhysicsCouplingsInspectorPanel
        selection={makeSelection("physics.couplings", "model:physics:couplings", "Couplings")}
      />,
    );
    expect(mounted.host.textContent).toContain("Interlayer (J1+J2)");
    mocks.sceneData.couplings = prevCouplings;

    // Unresolved clean default rebind (`allowCleanApply: true`)
    mounted.rerender(
      <UnresolvedPhysicsScopeInspectorPanel
        selection={makeSelection(
          "physics.scope.unresolved",
          "model:physics:unresolved",
          "Unresolved Physics",
        )}
      />,
    );
    const rebindBtn = findElement(
      mounted.host,
      (el) =>
        el.tagName === "BUTTON" &&
        Boolean(el.textContent?.includes("Rebind Orphaned Modules")) &&
        !el.hasAttribute("disabled"),
    );
    expect(rebindBtn).not.toBeNull();
  });

  it("commits uniform loads against the displayed revision and publishes only to the same client and session", async () => {
    mocks.sceneSessionScopeKey = "session-1";
    mounted = mountWave4TestElement(
      <GlobalPhysicsScopeInspectorPanel
        selection={makeSelection("physics.scope.global", "model:physics:global", "Global Physics")}
      />,
    );
    const add = findElement(mounted.host, (el) =>
      el.tagName === "BUTTON" && el.getAttribute("aria-label") === "Add Prescribed stress");
    expect(add).not.toBeNull();
    await act(async () => {
      add?.dispatchEvent(new TestEvent("click", { bubbles: true }));
    });
    expect(mocks.commitTransaction).toHaveBeenCalledWith(
      {
        kind: "merge_patch",
        base_revision: 7,
        merge_patch: { mechanical_loads: [{ kind: "prescribed_stress", stress: [0, 0, 0, 0, 0, 0] }] },
      },
      { sessionScopeKey: "session-1" },
    );
    expect(mocks.publishCommittedSceneResource).toHaveBeenCalledWith(
      expect.anything(), { revision: 8 }, 8, undefined, true, "session-1", "model-scope-client",
    );
  });

  it("shows a rejected load transaction without publishing the draft", async () => {
    mocks.sceneSessionScopeKey = "session-1";
    mocks.commitTransaction.mockRejectedValueOnce(new Error("Scene revision changed"));
    mounted = mountWave4TestElement(
      <GlobalPhysicsScopeInspectorPanel
        selection={makeSelection("physics.scope.global", "model:physics:global", "Global Physics")}
      />,
    );
    const add = findElement(mounted.host, (el) =>
      el.tagName === "BUTTON" && el.getAttribute("aria-label") === "Add Prescribed strain");
    expect(add).not.toBeNull();
    await act(async () => {
      add?.dispatchEvent(new TestEvent("click", { bubbles: true }));
    });
    expect(mounted.host.textContent).toContain("Scene revision changed");
    expect(mocks.publishCommittedSceneResource).not.toHaveBeenCalled();
  });

  it("matches backend external_field to Zeeman in GlobalPhysicsScopeInspectorPanel and invalidates PHYSICS_GRAPH_RESOURCE_KEY on toggle", async () => {
    const prevModules = mocks.physicsGraphModules;
    try {
      mocks.physicsGraphModules = [
        {
          id: "global:external_field",
          kind: "external_field",
          activation: "active",
          applies_to: [{ kind: "global" }],
        },
      ];
      mounted = mountWave4TestElement(
        <GlobalPhysicsScopeInspectorPanel
          selection={makeSelection("physics.scope.global", "model:physics:global", "Global Physics")}
        />,
      );

      // Clicking Configure Zeeman passes the matched graph module ID ("global:external_field").
      mocks.setSelection.mockClear();
      const configureZeeman = findElement(
        mounted.host,
        (el) =>
          el.tagName === "BUTTON" &&
          el.getAttribute("aria-label") === "Configure External magnetic field (Zeeman)",
      );
      expect(configureZeeman).not.toBeNull();
      act(() => {
        configureZeeman?.dispatchEvent(new TestEvent("click", { bubbles: true }));
      });
      expect(mocks.setSelection).toHaveBeenCalledWith(
        expect.objectContaining({
          ref: expect.objectContaining({
            physicsModuleId: "global:external_field",
            physicsModuleKind: "zeeman",
          }),
        }),
        "inspector",
      );

      // Toggling Zeeman invalidates PHYSICS_GRAPH_RESOURCE_KEY ("model.physics-graph").
      mocks.invalidate.mockClear();
      const zeemanSwitch = findElement(
        mounted.host,
        (el) =>
          el.getAttribute("role") === "switch" &&
          el.getAttribute("aria-label") === "Toggle External magnetic field (Zeeman)",
      );
      expect(zeemanSwitch).not.toBeNull();
      await act(async () => {
        zeemanSwitch?.dispatchEvent(new TestEvent("click", { bubbles: true }));
      });
      expect(mocks.invalidate).toHaveBeenCalledWith("model.physics-graph", expect.anything());
    } finally {
      mocks.physicsGraphModules = prevModules;
    }
  });
});
