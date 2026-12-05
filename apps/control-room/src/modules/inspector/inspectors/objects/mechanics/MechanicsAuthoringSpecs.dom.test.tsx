// @vitest-environment jsdom
import { act, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { SceneResource } from "@/kernel/api/apiTypes";
import { CommandRegistry } from "@/kernel/commands/CommandRegistry";
import type { Selection } from "@/kernel/selection/selectionTypes";
import { buildModelTree, flattenExplorerNodes } from "@/modules/explorer/builders/buildModelTree";
import { modelTreeSnapshotFromScene } from "@/modules/explorer/builders/sceneModelTreeAdapter";
import { selectionRefFromNode } from "@/modules/explorer/explorerSelection";
import {
  RIBBON_COMMANDS,
  RIBBON_PHYSICS_CREATE_ACOUSTIC_DRIVE_COMMAND,
  RIBBON_PHYSICS_CREATE_MECHANICAL_BC_COMMAND,
} from "@/modules/ribbon/ribbonCommands";
import { ALL_TAB_CONTENT } from "@/modules/ribbon/ribbonContributions";
import {
  createStudyStageDraft,
  studyStageDraftToSceneStage,
} from "@/modules/inspector/panels/StudyStageAuthoringModel";

import {
  AcousticDriveInspectorPanel,
  AcousticDrivesInspectorPanel,
  buildAcousticDriveFromDraft,
  buildMechanicalBcFromDraft,
  hydrateAcousticDriveDraft,
  hydrateMechanicalBcDraft,
  MechanicalBoundaryConditionInspectorPanel,
  MechanicalBoundaryConditionsInspectorPanel,
} from "./index";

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
vi.mock("@radix-ui/react-alert-dialog", () => ({
  Root: ({ children, open }: { children?: ReactNode; open?: boolean }) =>
    open ? <div role="alertdialog">{children}</div> : null,
  Trigger: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Portal: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Overlay: () => null,
  Content: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  Header: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  Footer: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  Title: ({ children }: { children?: ReactNode }) => <h2>{children}</h2>,
  Description: ({ children }: { children?: ReactNode }) => <p>{children}</p>,
  Action: ({ children, onClick }: { children?: ReactNode; onClick?: () => void }) => (
    <button type="button" onClick={onClick}>
      {children}
    </button>
  ),
  Cancel: ({ children, onClick }: { children?: ReactNode; onClick?: () => void }) => (
    <button type="button" onClick={onClick}>
      {children}
    </button>
  ),
}));
vi.mock("@radix-ui/react-select", () => ({
  Root: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  Trigger: ({ children, "aria-label": ariaLabel }: { children?: ReactNode; "aria-label"?: string }) => (
    <button aria-label={ariaLabel} type="button">
      {children}
    </button>
  ),
  Value: ({ placeholder }: { placeholder?: string }) => <span>{placeholder ?? ""}</span>,
  Icon: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Portal: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Content: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  Viewport: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  Item: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  ItemText: ({ children }: { children?: ReactNode }) => <span>{children}</span>,
  ItemIndicator: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Group: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  Label: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  Separator: () => <hr />,
  ScrollUpButton: () => null,
  ScrollDownButton: () => null,
}));

const mocks = vi.hoisted(() => ({
  sceneData: null as SceneResource | null,
  commitTransaction: vi.fn(),
  invalidate: vi.fn(),
  publishScene: vi.fn(),
  setSelection: vi.fn(),
}));

vi.mock("@/kernel/KernelContext", () => ({
  useKernel: () => ({
    api: {
      model: {
        commitTransaction: mocks.commitTransaction,
      },
    },
    resources: {
      invalidate: mocks.invalidate,
      invalidateAll: vi.fn(),
    },
    selection: {
      get: () => null,
      set: mocks.setSelection,
      subscribe: () => () => {},
    },
    bus: {
      emit: vi.fn(),
      on: () => () => {},
    },
    pendingForms: {
      register: () => () => {},
      hasDirtyForms: () => false,
    },
    authoringHistory: {
      record: vi.fn(),
    },
    layout: {
      openDocs: vi.fn(),
    },
  }),
}));

vi.mock("@/kernel/resources/geometryLifecycleResources", () => ({
  useSceneResource: () => ({
    data: mocks.sceneData,
    status: "ready",
    error: null,
    refresh: vi.fn(),
    sessionScopeKey: "sess-1",
  }),
  publishCommittedSceneResource: (...args: unknown[]) => mocks.publishScene(...args),
}));

function makeSceneWithMechanics(): SceneResource {
  return {
    revision: 7,
    objects: [
      { id: "yig_film", name: "YIG Film", role: "magnet", physics_stack: [] },
      { id: "ggg_sub", name: "GGG Substrate", role: "solid", physics_stack: [] },
    ],
    elasticity_modules: [
      {
        id: "yig_film_elasticity",
        object_id: "yig_film",
        density_kg_m3: 5170,
        stiffness: { symmetry: "cubic", c11_pa: 269e9, c12_pa: 107.7e9, c44_pa: 76.4e9 },
        damping: { kind: "none" },
      },
      {
        id: "ggg_sub_elasticity",
        object_id: "ggg_sub",
        density_kg_m3: 7080,
        stiffness: { symmetry: "cubic", c11_pa: 285.7e9, c12_pa: 114.9e9, c44_pa: 90.2e9 },
        damping: { kind: "none" },
      },
    ],
    mechanical_bcs: [
      { kind: "clamped", surface: "ggg_sub:z-" },
      { kind: "periodic", pair_id: "x_faces" },
    ],
    acoustic_drives: [
      {
        kind: "idt_surface_traction",
        drive_id: "saw-idt-1",
        object_id: "yig_film",
        surface: "z+",
        center_m: [0, 0, 0],
        direction: [1, 0, 0],
        pitch_m: 100e-9,
        finger_pairs: 4,
        metallization_ratio: 0.5,
        aperture_m: 500e-9,
        traction_amplitude_pa: [0, 0, 1e6],
        frequency_hz: 5e9,
        phase_rad: 0,
      },
    ],
  } as unknown as SceneResource;
}

let root: Root;
let container: HTMLDivElement;

beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
  mocks.sceneData = makeSceneWithMechanics();
  mocks.commitTransaction.mockReset();
  mocks.commitTransaction.mockImplementation(async (req: { merge_patch?: Record<string, unknown> }) => ({
    scene_revision: 8,
    committed_scene: {
      ...mocks.sceneData,
      revision: 8,
      ...(req.merge_patch ?? {}),
    },
  }));
  mocks.invalidate.mockReset();
  mocks.publishScene.mockReset();
  mocks.setSelection.mockReset();
});

afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  vi.unstubAllGlobals();
});

describe("Mechanical BCs & Acoustic Drives Explorer, Ribbon, Inspector DOM, and Stage Mechanics Preservation", () => {
  it("projects mechanical_bcs and acoustic_drives into Model Explorer and routes selections to dedicated refs", () => {
    const scene = makeSceneWithMechanics();
    const snapshot = modelTreeSnapshotFromScene(scene, {
      physicsGraph: {
        schema_version: "physics_graph.v1",
        modules: [
          {
            id: "saw-idt-1",
            kind: "acoustic_drive",
            applies_to: [{ kind: "object", object_id: "yig_film" }],
            activation: "active",
          },
        ],
        edges: [],
      },
      physicsGraphStatus: "ready",
    });

    expect(snapshot.mechanicalBcs).toHaveLength(2);
    expect(snapshot.acousticDrives).toHaveLength(1);

    const tree = buildModelTree(snapshot);
    const flat = flattenExplorerNodes(tree);

    const bcRoot = flat.find((n) => n.id === "model:physics:mechanical-bcs");
    const bcChild0 = flat.find((n) => n.id === "model:physics:mechanical-bcs:0");
    const driveRoot = flat.find((n) => n.id === "model:physics:acoustic-drives");
    const driveChild = flat.find((n) => n.id === "model:physics:acoustic-drives:saw-idt-1");
    const graphAcousticNode = flat.find(
      (n) => n.kind === "physics.module" && n.physicsModuleKind === "acoustic_drive",
    );

    expect(bcRoot?.badge).toBe("2");
    expect(bcChild0?.kind).toBe("physics.mechanical-bc");
    expect(driveRoot?.badge).toBe("1");
    expect(driveChild?.kind).toBe("physics.acoustic-drive");
    expect(graphAcousticNode).toBeDefined();

    expect(selectionRefFromNode(bcRoot!)).toMatchObject({
      type: "model-scope",
      kind: "physics.mechanical-bcs",
    });
    expect(selectionRefFromNode(bcChild0!)).toMatchObject({
      type: "mechanical-bc",
      kind: "physics.mechanical-bc",
      mechanicalBcIndex: 0,
    });
    expect(selectionRefFromNode(driveRoot!)).toMatchObject({
      type: "model-scope",
      kind: "physics.acoustic-drives",
    });
    expect(selectionRefFromNode(driveChild!)).toMatchObject({
      type: "acoustic-drive",
      kind: "physics.acoustic-drive",
      acousticDriveId: "saw-idt-1",
    });
    // Clicking the physics-graph acoustic_drive module also opens AcousticDriveInspectorPanel
    expect(selectionRefFromNode(graphAcousticNode!)).toMatchObject({
      type: "acoustic-drive",
      kind: "physics.acoustic-drive",
      acousticDriveId: "saw-idt-1",
    });
  });

  it("exposes live Mechanical BC and Acoustic Drive actions in the Physics ribbon tab and executes draft commands", async () => {
    const mechGroup = ALL_TAB_CONTENT.physics.groups.find((g) => g.id === "physics-mechanics");
    expect(mechGroup).toBeDefined();
    expect(mechGroup?.actions.map((a) => a.id)).toEqual([
      "physics-add-mechanical-bc",
      "physics-add-acoustic-drive",
      "physics-add-electric-bc",
      "physics-add-mechanical-interface",
    ]);

    const selections: unknown[] = [];
    const registry = new CommandRegistry();
    for (const command of RIBBON_COMMANDS) {
      registry.register(command);
    }

    const bcRes = await registry.execute(RIBBON_PHYSICS_CREATE_MECHANICAL_BC_COMMAND, {
      input: { kind: "roller_symmetry" },
      selection: { set: (s) => selections.push(s), get: () => null } as never,
      source: "ribbon",
    });
    expect(bcRes.status).toBe("completed");
    expect(selections[0]).toMatchObject({
      kind: "physics.mechanical-bc",
      nodeId: "model:physics:mechanical-bcs:draft:roller_symmetry",
      ref: { type: "mechanical-bc", draft: true, defaultKind: "roller_symmetry" },
    });

    const driveRes = await registry.execute(RIBBON_PHYSICS_CREATE_ACOUSTIC_DRIVE_COMMAND, {
      input: { kind: "picosecond_laser_strain" },
      selection: {
        set: (s) => selections.push(s),
        get: () => ({ objectId: "yig_film" }),
      } as never,
      source: "ribbon",
    });
    expect(driveRes.status).toBe("completed");
    expect(selections[1]).toMatchObject({
      kind: "physics.acoustic-drive",
      objectId: "yig_film",
      nodeId: "model:physics:acoustic-drives:draft:picosecond_laser_strain",
      ref: { type: "acoustic-drive", draft: true, defaultKind: "picosecond_laser_strain" },
    });
  });

  it("renders Mechanical BCs root & draft editor panels and commits a new BC via atomic merge_patch", async () => {
    const rootSel: Selection = {
      kind: "physics.mechanical-bcs",
      label: "Mechanical BCs",
      moduleSource: "explorer",
      nodeId: "model:physics:mechanical-bcs",
      objectId: null,
      ref: { kind: "physics.mechanical-bcs", nodeId: "model:physics:mechanical-bcs", scopeId: "mechanical-bcs", type: "model-scope" },
    };
    await act(async () => {
      root.render(<MechanicalBoundaryConditionsInspectorPanel selection={rootSel} />);
    });
    expect(container.textContent).toContain("Mechanical Boundary Conditions");
    expect(container.textContent).toContain("ggg_sub:z-");
    expect(container.textContent).toContain("x_faces");

    const draftSel: Selection = {
      kind: "physics.mechanical-bc",
      label: "New Traction BC",
      moduleSource: "ribbon",
      nodeId: "model:physics:mechanical-bcs:draft:prescribed_traction",
      objectId: null,
      ref: {
        defaultKind: "prescribed_traction",
        draft: true,
        kind: "physics.mechanical-bc",
        nodeId: "model:physics:mechanical-bcs:draft:prescribed_traction",
        type: "mechanical-bc",
      },
    };
    await act(async () => {
      root.render(<MechanicalBoundaryConditionInspectorPanel selection={draftSel} />);
    });
    const addBtn = Array.from(container.querySelectorAll("button")).find(
      (b) => b.textContent?.includes("Add Mechanical BC"),
    );
    expect(addBtn).toBeDefined();
    expect(addBtn!.disabled).toBe(false);

    await act(async () => {
      addBtn!.click();
    });
    expect(mocks.commitTransaction).toHaveBeenCalledTimes(1);
    expect(mocks.commitTransaction).toHaveBeenCalledWith({
      kind: "merge_patch",
      base_revision: 7,
      merge_patch: {
        mechanical_bcs: [
          { kind: "clamped", surface: "ggg_sub:z-" },
          { kind: "periodic", pair_id: "x_faces" },
          { kind: "prescribed_traction", surface: "yig_film:z+", t: [0, 0, 1e6] },
        ],
      },
    });
  });

  it("renders Acoustic Drives root & draft editor panels and commits a new Picosecond Laser drive via merge_patch", async () => {
    const rootSel: Selection = {
      kind: "physics.acoustic-drives",
      label: "Acoustic Drives",
      moduleSource: "explorer",
      nodeId: "model:physics:acoustic-drives",
      objectId: null,
      ref: { kind: "physics.acoustic-drives", nodeId: "model:physics:acoustic-drives", scopeId: "acoustic-drives", type: "model-scope" },
    };
    await act(async () => {
      root.render(<AcousticDrivesInspectorPanel selection={rootSel} />);
    });
    expect(container.textContent).toContain("Acoustic & Optoacoustic Drives");
    expect(container.textContent).toContain("saw-idt-1");

    const draftSel: Selection = {
      kind: "physics.acoustic-drive",
      label: "New Laser Drive",
      moduleSource: "ribbon",
      nodeId: "model:physics:acoustic-drives:draft:picosecond_laser_strain",
      objectId: "yig_film",
      ref: {
        defaultKind: "picosecond_laser_strain",
        draft: true,
        kind: "physics.acoustic-drive",
        nodeId: "model:physics:acoustic-drives:draft:picosecond_laser_strain",
        type: "acoustic-drive",
      },
    };
    await act(async () => {
      root.render(<AcousticDriveInspectorPanel selection={draftSel} />);
    });
    const addBtn = Array.from(container.querySelectorAll("button")).find(
      (b) => b.textContent?.includes("Add Acoustic Drive"),
    );
    expect(addBtn).toBeDefined();
    expect(addBtn!.disabled).toBe(false);

    await act(async () => {
      addBtn!.click();
    });
    expect(mocks.commitTransaction).toHaveBeenCalledTimes(1);
    const callArg = mocks.commitTransaction.mock.calls[0]?.[0];
    expect(callArg.kind).toBe("merge_patch");
    expect(callArg.merge_patch.acoustic_drives).toHaveLength(2);
    expect(callArg.merge_patch.acoustic_drives[1]).toMatchObject({
      kind: "picosecond_laser_strain",
      drive_id: "laser-drive-1",
      object_id: "yig_film",
      surface: "z+",
    });
  });

  it("round-trips BC & Acoustic Drive draft hydration builders losslessly and preserves stage mechanics / Taylor-Hood keys", () => {
    const pml = {
      kind: "ade_cfs_pml" as const,
      faces: ["ggg_sub:x-", "ggg_sub:x+"],
      width_m: 150e-9,
      target_reflection: 1e-5,
      f0_hz: 8e9,
    };
    expect(buildMechanicalBcFromDraft(hydrateMechanicalBcDraft(pml, 0, false))).toEqual(pml);

    const harmonic = {
      kind: "harmonic_surface_traction" as const,
      drive_id: "h-1",
      object_id: "yig_film",
      surface: "z+",
      traction_phasor_pa: [
        [1e5, -2e5],
        [0, 3e5],
        [4e6, 0],
      ] as [[number, number], [number, number], [number, number]],
    };
    expect(buildAcousticDriveFromDraft(hydrateAcousticDriveDraft(harmonic, false))).toEqual(harmonic);

    // Stage mechanics & Taylor-Hood metadata preserved across Run stage edits
    const rawRun = {
      kind: "run",
      stage_id: "run-1",
      until_seconds: "1e-9",
      mechanics: { kind: "elastodynamics", mechanical_dt: 1e-13 },
      displacement_order: 2,
      use_taylor_hood_p2_p1: true,
    };
    const stageDraft = createStudyStageDraft(rawRun, 0);
    const serialized = studyStageDraftToSceneStage(stageDraft);
    expect(serialized.mechanics).toEqual(rawRun.mechanics);
    expect(serialized.displacement_order).toBe(2);
    expect(serialized.use_taylor_hood_p2_p1).toBe(true);
  });
});
