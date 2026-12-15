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
  buildBaselineMaterialDraft,
  buildCanonicalElasticityModuleIR,
  buildCanonicalPiezoelectricModuleIR,
  buildMaterialHeaderFacts,
  validateDraftFiniteStrainCompatibility,
  validateDraftPiezoelectricModule,
} from "@/modules/inspector/inspectors/objects/material";
import { buildAtomicMaterialCommitMergePatch } from "@/modules/inspector/inspectors/objects/material/materialCanonicalPatch";
import {
  ElasticityModuleCard,
  type ElasticityModuleCardValue,
} from "@/modules/inspector/inspectors/objects/physics/ElasticityModuleCard";
import {
  buildElasticityAndMagnetoelasticObjectParams,
} from "@/modules/inspector/inspectors/objects/physics/ThermalAndTransportPhysicsSpecs";
import { hydratePhysicsModuleBaseline } from "@/modules/inspector/inspectors/objects/physics/physicsModuleHydration";
import {
  RIBBON_COMMANDS,
  RIBBON_PHYSICS_CREATE_ELECTRIC_BC_COMMAND,
  RIBBON_PHYSICS_CREATE_MECHANICAL_INTERFACE_COMMAND,
} from "@/modules/ribbon/ribbonCommands";
import { ALL_TAB_CONTENT } from "@/modules/ribbon/ribbonContributions";
import { findPiezoelectricPreset } from "@/shared/domain/physics/piezoelectricPresets";

import {
  ElectricBoundaryConditionInspectorPanel,
  ElectricBoundaryConditionsInspectorPanel,
  MechanicalInterfaceInspectorPanel,
  MechanicalInterfacesInspectorPanel,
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
    },
  }),
}));

vi.mock("@/kernel/resources/geometryLifecycleResources", () => ({
  publishCommittedSceneResource: mocks.publishScene,
  useSceneResource: () => ({
    data: mocks.sceneData,
    status: "ready",
    error: null,
    refetch: vi.fn(),
  }),
}));

function makeV22Scene(): SceneResource {
  const yz = findPiezoelectricPreset("YZ-LiNbO3")!;
  return {
    revision: 15,
    objects: [
      { id: "ni", name: "Ni Film", role: "magnet", material_ref: "mat-ni", physics_stack: [] },
      { id: "linbo3", name: "YZ-LiNbO3 Substrate", role: "solid", material_ref: "mat-ln", physics_stack: [] },
    ],
    materials: [
      {
        id: "mat-ni",
        name: "Nickel",
        material_class: "magnetoelastic",
        properties: { Ms: 490e3, Aex: 9e-12, alpha: 0.02, density_kg_m3: 8900, elastic_symmetry: "isotropic", youngs_modulus_pa: 200e9, poissons_ratio: 0.31 },
      },
      {
        id: "mat-ln",
        name: "YZ-LiNbO3",
        material_class: "elastic_solid",
        properties: { density_kg_m3: 4647, elastic_symmetry: "trigonal_3m", c11_pa: 203e9, c12_pa: 53e9, c13_pa: 75e9, c14_pa: 9e9, c33_pa: 245e9, c44_pa: 60e9 },
      },
    ],
    elasticity_modules: [
      {
        id: "ni_elasticity",
        object_id: "ni",
        density_kg_m3: 8900,
        stiffness: { symmetry: "isotropic", lambda_pa: 124.2e9, mu_pa: 76.3e9 },
        kinematics: "green_lagrange",
        constitutive_model: "neo_hookean",
      },
      {
        id: "linbo3_elasticity",
        object_id: "linbo3",
        density_kg_m3: 4647,
        stiffness: {
          symmetry: "trigonal_3m",
          c11_pa: 203e9,
          c12_pa: 53e9,
          c13_pa: 75e9,
          c14_pa: 9e9,
          c33_pa: 245e9,
          c44_pa: 60e9,
        },
        crystal_rotation_so3: yz.crystalRotationSo3,
      },
    ],
    piezoelectric_modules: [
      {
        id: "linbo3_piezoelectric",
        object_id: "linbo3",
        e_voigt_c_per_m2: yz.eVoigtCPerM2,
        epsilon_s_upper_f_per_m: yz.epsilonSUpperFPerM,
        free_charge_density_c_per_m3: 0,
        crystal_rotation_so3: yz.crystalRotationSo3,
      },
    ],
    electric_bcs: [
      { kind: "grounded", surface: "linbo3:z-" },
      { kind: "floating_electrode", electrode_id: "rx_pad", surface: "linbo3:x+", total_charge_c: 0 },
    ],
    mechanical_interfaces: [
      {
        kind: "schoenberg_linear_slip",
        id: "ni_linbo3_slip",
        object_a: "ni",
        object_b: "linbo3",
        k_n_pa_per_m: 1e18,
        k_t1_pa_per_m: 5e17,
        k_t2_pa_per_m: 5e17,
        d_n_pa_s_per_m: 0,
        d_t1_pa_s_per_m: 0,
        d_t2_pa_s_per_m: 0,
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
  mocks.sceneData = makeV22Scene();
  mocks.commitTransaction.mockReset();
  mocks.invalidate.mockReset();
  mocks.publishScene.mockReset();
  mocks.setSelection.mockReset();
});

afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  vi.unstubAllGlobals();
});

describe("Magnetoelastic v2.2 Control Room UI (Finite Strain, Piezoelectricity, Electric BCs, Schoenberg Interfaces)", () => {
  it("hydrates, validates, and omits default kinematics/constitutive_model while round-tripping finite strain & piezoelectric modules", () => {
    const scene = makeV22Scene();

    // 1. Finite-strain Neo-Hookean on isotropic Ni hydrates & emits cleanly
    const niDraft = buildBaselineMaterialDraft("ni", "Ni Film", scene);
    expect(niDraft.elasticKinematics).toBe("green_lagrange");
    expect(niDraft.finiteStrainConstitutiveModel).toBe("neo_hookean");
    expect(validateDraftFiniteStrainCompatibility(niDraft)).toBeNull();
    const niFacts = buildMaterialHeaderFacts(niDraft);
    expect(niFacts.some((f) => f.id === "finite-strain" && String(f.value).includes("Neo-Hookean"))).toBe(true);

    const niIr = buildCanonicalElasticityModuleIR("ni", niDraft, null);
    expect(niIr.kinematics).toBe("green_lagrange");
    expect(niIr.constitutive_model).toBe("neo_hookean");

    // Switching back to small_strain + SVK omits both keys on wire!
    const smallIr = buildCanonicalElasticityModuleIR(
      "ni",
      { ...niDraft, elasticKinematics: "small_strain", finiteStrainConstitutiveModel: "saint_venant_kirchhoff" },
      null,
    );
    expect("kinematics" in smallIr).toBe(false);
    expect("constitutive_model" in smallIr).toBe(false);

    // Fail-closed: Neo-Hookean on non-isotropic symmetry rejected
    expect(
      validateDraftFiniteStrainCompatibility({ ...niDraft, elasticSymmetry: "cubic" }),
    ).toMatch(/isotropic/i);

    // 2. Piezoelectric YZ-LiNbO3 hydrates, validates, surfaces header fact, and commits atomically
    const lnDraft = buildBaselineMaterialDraft("linbo3", "YZ-LiNbO3 Substrate", scene);
    expect(lnDraft.piezoelectricEnabled).toBe(true);
    expect(validateDraftPiezoelectricModule(lnDraft)).toBeNull();
    expect(validateDraftPiezoelectricModule({
      ...lnDraft,
      crystalRotationSo3: [[1, 0, 0], [0, 1, 0], [0, 0, 1]],
      piezoCrystalRotationSo3: [[0, 0, 1], [1, 0, 0], [0, 1, 0]],
    })).toMatch(/elasticity/i);
    expect(validateDraftPiezoelectricModule({
      ...lnDraft,
      piezoCrystalRotationSo3: [[1, 0, 0], [0, 1, 0], [0, 0, -1]],
    })).toMatch(/rotation|determinant/i);
    expect(validateDraftPiezoelectricModule({
      ...lnDraft,
      piezoCrystalRotationSo3: null,
    })).toBeNull();
    expect(buildMaterialHeaderFacts(lnDraft).some((f) => f.id === "piezoelectric")).toBe(true);

    const piezoIr = buildCanonicalPiezoelectricModuleIR("linbo3", {
      eVoigtCPerM2: lnDraft.piezoEVoigtCPerM2,
      epsilonSUpperFPerM: lnDraft.piezoEpsilonSUpperFPerM,
      freeChargeDensityCPerM3: lnDraft.piezoFreeChargeDensityCPerM3,
      crystalRotationSo3: lnDraft.piezoCrystalRotationSo3,
    });
    expect(piezoIr.id).toBe("linbo3_piezoelectric");

    const atomicPatch = buildAtomicMaterialCommitMergePatch({
      sceneData: scene,
      objectId: "linbo3",
      draft: { ...lnDraft, piezoFreeChargeDensityCPerM3: 1e-5 },
      prev: lnDraft,
      resolvedMatId: "mat-ln",
      resolvedMaterialClass: "elastic_solid",
      propertiesPayload: {},
      prevProperties: {},
      isExplicitUnassign: false,
      shouldCreateNewMaterial: false,
      materialReassigned: false,
      constantsChanged: false,
      needsConstitutivePatch: false,
      needsElasticityModuleSync: false,
      effectiveElasticityActive: true,
      needsMagnetoelasticModuleSync: false,
      effectiveMagnetoelasticActive: false,
      needsPiezoelectricModuleSync: true,
      effectivePiezoelectricActive: true,
      effectiveUniaxialDraft: lnDraft,
      uniaxialChanged: false,
      effectiveCubicEnabled: false,
      cubicChanged: false,
      optInObjectInteractions: [],
      enableDemag: false,
      enableExchange: false,
    });
    const patchedPiezos = atomicPatch.mergePatch.piezoelectric_modules as Array<Record<string, unknown>>;
    expect(patchedPiezos).toHaveLength(1);
    expect(patchedPiezos[0]?.free_charge_density_c_per_m3).toBe(1e-5);

    // 3. PhysicsModuleDraft elasticity hydration + omission of defaults
    const physDraft = hydratePhysicsModuleBaseline({
      matId: "mat-ni",
      matProperties: {},
      moduleKind: "elasticity",
      objectId: "ni",
      objectInteractionData: null,
      objectInteractionStatus: "idle",
      physicsActivation: "active",
      physicsGraphModuleCount: 0,
      physicsGraphStatus: "idle",
      physicsModuleId: "ni_elasticity",
      rawKind: "elasticity",
      scene,
      sceneObj: scene.objects![0],
      sceneStudy: null,
      scopeKind: "object",
      selectedGraphModule: null,
    });
    expect(physDraft.elasticKinematics).toBe("green_lagrange");
    expect(physDraft.elasticConstitutiveModel).toBe("neo_hookean");
    const glParams = buildElasticityAndMagnetoelasticObjectParams(physDraft)!;
    expect(glParams.kinematics).toBe("green_lagrange");
    expect(glParams.constitutive_model).toBe("neo_hookean");
    const resetParams = buildElasticityAndMagnetoelasticObjectParams({
      ...physDraft,
      elasticKinematics: "small_strain",
      elasticConstitutiveModel: "saint_venant_kirchhoff",
    })!;
    expect("kinematics" in resetParams).toBe(false);
    expect("constitutive_model" in resetParams).toBe(false);
  });

  it("surfaces live finite-strain note and Neo-Hookean symmetry error in ElasticityModuleCard", async () => {
    const val: ElasticityModuleCardValue = {
      symmetry: "cubic",
      densityKgM3: 5170,
      lambdaPa: 107.7e9,
      muPa: 76.4e9,
      c11: 269e9,
      c12: 107.7e9,
      c13: 75e9,
      c14: 0,
      c22: 269e9,
      c23: 107.7e9,
      c33: 269e9,
      c44: 76.4e9,
      c55: 76.4e9,
      c66: 76.4e9,
      upperTrianglePa: new Array(21).fill(0),
      dampingKind: "none",
      rayleighAlphaPerS: 0,
      rayleighBetaS: 0,
      massProportionalEtaPerS: 0,
      kelvinVoigtViscosityPaS: new Array(21).fill(0),
      thermalBathEnabled: false,
      kinematics: "green_lagrange",
      constitutiveModel: "neo_hookean",
    };
    await act(async () => {
      root.render(<ElasticityModuleCard value={val} onChange={() => {}} />);
    });
    expect(container.querySelector('[data-testid="finite-strain-spectral-note"]')?.textContent).toContain(
      "Eigenmodes",
    );
    expect(container.querySelector('[role="alert"]')?.textContent).toMatch(/isotropic/i);
  });

  it("populates Explorer nodes and dispatches Ribbon commands for electric_bcs and mechanical_interfaces", async () => {
    const scene = makeV22Scene();
    const snapshot = modelTreeSnapshotFromScene(scene);
    expect(snapshot.electricBcs).toHaveLength(2);
    expect(snapshot.mechanicalInterfaces).toHaveLength(1);

    const nodes = flattenExplorerNodes(buildModelTree(snapshot));
    const electricRoot = nodes.find((n) => n.id === "model:physics:electric-bcs");
    const electricItem = nodes.find((n) => n.id === "model:physics:electric-bcs:1");
    const ifaceRoot = nodes.find((n) => n.id === "model:physics:mechanical-interfaces");
    const ifaceItem = nodes.find((n) => n.id === "model:physics:mechanical-interfaces:ni_linbo3_slip");
    expect(electricRoot?.kind).toBe("physics.electric-bcs");
    expect(electricItem?.kind).toBe("physics.electric-bc");
    expect(ifaceRoot?.kind).toBe("physics.mechanical-interfaces");
    expect(ifaceItem?.kind).toBe("physics.mechanical-interface");
    expect(selectionRefFromNode(electricItem!)).toMatchObject({
      type: "electric-bc",
      electricBcIndex: 1,
    });
    expect(selectionRefFromNode(ifaceItem!)).toMatchObject({
      type: "mechanical-interface",
      mechanicalInterfaceId: "ni_linbo3_slip",
    });

    // Ribbon physics-mechanics group contains Electric BC & Slip Interface actions
    const mechGroup = ALL_TAB_CONTENT.physics.groups.find((g) => g.id === "physics-mechanics");
    expect(mechGroup?.actions.some((a) => a.commandId === RIBBON_PHYSICS_CREATE_ELECTRIC_BC_COMMAND)).toBe(true);
    expect(
      mechGroup?.actions.some((a) => a.commandId === RIBBON_PHYSICS_CREATE_MECHANICAL_INTERFACE_COMMAND),
    ).toBe(true);

    // Execute both Ribbon commands
    const registry = new CommandRegistry();
    for (const cmd of RIBBON_COMMANDS) registry.register(cmd);
    let selected: Omit<Selection, "moduleSource"> | null = null;
    const selectionMock = {
      get: () => selected,
      set: (next: Omit<Selection, "moduleSource">) => {
        selected = next;
      },
    };
    await registry.execute(RIBBON_PHYSICS_CREATE_ELECTRIC_BC_COMMAND, {
      selection: selectionMock as never,
      source: "ribbon",
      input: { kind: "idt_voltage_drive" },
    });
    expect(selected).toMatchObject({
      kind: "physics.electric-bc",
      ref: { type: "electric-bc", draft: true, defaultKind: "idt_voltage_drive" },
    });

    await registry.execute(RIBBON_PHYSICS_CREATE_MECHANICAL_INTERFACE_COMMAND, {
      selection: selectionMock as never,
      source: "ribbon",
      input: { kind: "schoenberg_linear_slip" },
    });
    expect(selected).toMatchObject({
      kind: "physics.mechanical-interface",
      ref: {
        type: "mechanical-interface",
        draft: true,
        defaultKind: "schoenberg_linear_slip",
      },
    });
  });

  it("mounts ElectricBoundaryConditions and MechanicalInterfaces inspectors and commits via merge_patch", async () => {
    mocks.commitTransaction.mockResolvedValue({
      scene_revision: 16,
      committed_scene: makeV22Scene(),
    });

    // 1. Electric BCs overview
    await act(async () => {
      root.render(
        <ElectricBoundaryConditionsInspectorPanel
          selection={{
            kind: "physics.electric-bcs",
            label: "Electric BCs",
            nodeId: "model:physics:electric-bcs",
            objectId: null,
            moduleSource: "explorer",
          }}
        />,
      );
    });
    expect(container.textContent).toContain("Electric Boundary Conditions");
    expect(container.textContent).toContain("rx_pad");

    // 2. New IDT Voltage Drive draft -> Create Electric BC
    await act(async () => {
      root.render(
        <ElectricBoundaryConditionInspectorPanel
          selection={{
            kind: "physics.electric-bc",
            label: "New IDT voltage BC",
            nodeId: "model:physics:electric-bcs:draft:idt_voltage_drive",
            objectId: "linbo3",
            moduleSource: "ribbon",
            ref: {
              type: "electric-bc",
              kind: "physics.electric-bc",
              nodeId: "model:physics:electric-bcs:draft:idt_voltage_drive",
              draft: true,
              defaultKind: "idt_voltage_drive",
            },
          }}
        />,
      );
    });
    const createElectricBtn = Array.from(container.querySelectorAll("button")).find((b) =>
      b.textContent?.includes("Create Electric BC"),
    );
    expect(createElectricBtn).not.toBeNull();
    expect(createElectricBtn!.disabled).toBe(false);
    await act(async () => {
      createElectricBtn!.click();
    });
    expect(mocks.commitTransaction).toHaveBeenCalledTimes(1);
    const elecPatch = mocks.commitTransaction.mock.calls[0]![0].merge_patch.electric_bcs as Array<
      Record<string, unknown>
    >;
    expect(elecPatch).toHaveLength(3);
    expect(elecPatch[2]?.kind).toBe("idt_voltage_drive");
    expect(elecPatch[2]?.object_id).toBe("linbo3");

    // 3. Mechanical Interfaces overview & existing Schoenberg interface editor
    await act(async () => {
      root.render(
        <MechanicalInterfacesInspectorPanel
          selection={{
            kind: "physics.mechanical-interfaces",
            label: "Mechanical Interfaces",
            nodeId: "model:physics:mechanical-interfaces",
            objectId: null,
            moduleSource: "explorer",
          }}
        />,
      );
    });
    expect(container.textContent).toContain("Compliant Mechanical Interfaces");
    expect(container.textContent).toContain("ni_linbo3_slip");

    // 4. Draft Schoenberg interface between new pair when existing is empty -> Create Interface
    mocks.sceneData = { ...makeV22Scene(), mechanical_interfaces: [] };
    mocks.commitTransaction.mockClear();
    await act(async () => {
      root.render(
        <MechanicalInterfaceInspectorPanel
          selection={{
            kind: "physics.mechanical-interface",
            label: "New Schoenberg Interface",
            nodeId: "model:physics:mechanical-interfaces:draft:schoenberg_linear_slip",
            objectId: null,
            moduleSource: "ribbon",
            ref: {
              type: "mechanical-interface",
              kind: "physics.mechanical-interface",
              nodeId: "model:physics:mechanical-interfaces:draft:schoenberg_linear_slip",
              draft: true,
              defaultKind: "schoenberg_linear_slip",
            },
          }}
        />,
      );
    });
    const createIfaceBtn = Array.from(container.querySelectorAll("button")).find((b) =>
      b.textContent?.includes("Create Interface"),
    );
    expect(createIfaceBtn).not.toBeNull();
    expect(createIfaceBtn!.disabled).toBe(false);
    await act(async () => {
      createIfaceBtn!.click();
    });
    expect(mocks.commitTransaction).toHaveBeenCalledTimes(1);
    const ifacePatch = mocks.commitTransaction.mock.calls[0]![0].merge_patch
      .mechanical_interfaces as Array<Record<string, unknown>>;
    expect(ifacePatch).toHaveLength(1);
    expect(ifacePatch[0]?.kind).toBe("schoenberg_linear_slip");
    expect(ifacePatch[0]?.object_a).toBe("ni");
    expect(ifacePatch[0]?.object_b).toBe("linbo3");
  });
});
