import { act, createContext, type ReactNode, useContext } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import {
  MODEL_MATERIAL_PATH,
  MODEL_OBJECT_INTERACTION_PATH,
  MODEL_SCENE_PATH,
} from "@/kernel/api/apiPaths";
import type {
  MaterialLibraryEntryResource,
  SceneMaterialResource,
  SceneResource,
} from "@/kernel/api/apiTypes";
import { ControlRoomApiError } from "@/kernel/api/ControlRoomApi";
import type { MaterialCatalogSelection } from "@/shared/domain/material/materialLibrary";
import { resetSharedResourceRuntimeStoreForTests, sharedResourceRuntimeStore } from "@/kernel/resources/ResourceRuntimeStore";
import { resourceRuntimeKeyForClientScope } from "@/kernel/resources/resourceClientScope";
import type { Selection } from "@/kernel/selection/selectionTypes";

import {
  findElement,
  findElements,
  mountWave4TestElement,
  type TestElement,
  TestEvent,
} from "../model-roots/wave4TestDom.test-support";

const SelectMockContext = createContext<{
  value?: string;
  onValueChange?: (val: string) => void;
}>({});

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
vi.mock("@radix-ui/react-popover", () => ({
  Root: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Trigger: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Anchor: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Portal: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Content: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  Close: ({ children }: { children?: ReactNode }) => <>{children}</>,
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
vi.mock("@radix-ui/react-select", () => ({
  Root: ({
    children,
    value,
    onValueChange,
  }: {
    children?: ReactNode;
    value?: string;
    onValueChange?: (val: string) => void;
  }) => (
    <SelectMockContext.Provider value={{ value, onValueChange }}>
      <div>{children}</div>
    </SelectMockContext.Provider>
  ),
  Trigger: ({ children }: { children?: ReactNode }) => <button type="button">{children}</button>,
  Value: ({ placeholder }: { placeholder?: string }) => <span>{placeholder}</span>,
  Icon: ({ children }: { children?: ReactNode }) => <span>{children}</span>,
  Portal: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Content: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  Viewport: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  Group: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  Label: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  Item: ({ children, value }: { children?: ReactNode; value: string }) => {
    const ctx = useContext(SelectMockContext);
    return (
      <button
        data-select-item-value={value}
        type="button"
        onClick={() => ctx.onValueChange?.(value)}
      >
        {children}
      </button>
    );
  },
  ItemText: ({ children }: { children?: ReactNode }) => <span>{children}</span>,
  ItemIndicator: ({ children }: { children?: ReactNode }) => <span>{children}</span>,
  ScrollUpButton: () => null,
  ScrollDownButton: () => null,
  Separator: () => <hr />,
}));

function defaultSceneFixture(): SceneResource {
  return {
    revision: 21,
    materials: [
      {
        id: "shared-co",
        name: "Cobalt Film",
        properties: { Ms: 1.42e6, Aex: 30e-12, alpha: 0.01 },
        references: [
          {
            label: "Co reference",
            url: "https://doi.org/10.1063/1.1724669",
            citation: "J. Appl. Phys. 32, 344S (1961)",
          },
        ],
        source: {
          catalog_id: "builtin:cobalt",
          catalog_revision: 3,
          name: "Cobalt",
          kind: "builtin",
          properties: { Ms: 1.4e6, Aex: 30e-12, alpha: 0.01, Dind: null, Dbulk: null },
          references: [
            {
              label: "Co reference",
              url: "https://doi.org/10.1063/1.1724669",
              citation: "J. Appl. Phys. 32, 344S (1961)",
            },
          ],
        },
      },
    ],
    objects: [
      {
        id: "disk-a",
        name: "Disk A",
        role: "magnet",
        material_ref: "shared-co",
        physics_stack: [
          {
            kind: "uniaxial_anisotropy",
            enabled: true,
            params: { ku1: -2.0e5, ku2: 1.5e5, axis: [0, 0, 1] },
          },
        ],
      },
      {
        id: "disk-b",
        name: "Disk B",
        role: "magnet",
        material_ref: "shared-co",
      },
    ],
  };
}

const mocks = vi.hoisted(() => ({
  sceneData: null as unknown as SceneResource,
  sceneRefetch: vi.fn(),
  materialRefetch: vi.fn(),
  uniaxialRefetch: vi.fn(),
  useObjectInteractionResource: vi.fn(),
  sessionIdentity: {
    sessionId: "s1",
    sessionEpoch: "e1",
    requestScopeEpoch: "r1",
  },
  lastDialogProps: null as null | {
    open: boolean;
    onOpenChange: (open: boolean) => void;
    onUseMaterial?: (selection: MaterialCatalogSelection) => Promise<void>;
    modelMaterial?: SceneMaterialResource;
    targetObjectRole?: string | null;
  },
  sceneLoad: vi.fn(),
  createMaterial: vi.fn(),
  patchMaterialAsset: vi.fn(),
  patchObjectInteraction: vi.fn(),
  patchObject: vi.fn(),
  commitTransaction: vi.fn(),
  invalidate: vi.fn(),
  invalidatePrefix: vi.fn(),
  publishCommittedSceneResource: vi.fn(),
  historyRecord: vi.fn(),
}));

vi.mock("@/kernel/KernelContext", () => ({
  useKernel: () => ({
    api: {
      resourceCacheScope: "object-material-client",
      model: {
        scene: mocks.sceneLoad,
        createMaterial: mocks.createMaterial,
        patchMaterialAsset: mocks.patchMaterialAsset,
        patchObjectInteraction: mocks.patchObjectInteraction,
        patchObject: mocks.patchObject,
        commitTransaction: mocks.commitTransaction,
      },
    },
    authoringHistory: {
      getGeneration: () => 1,
      record: mocks.historyRecord,
    },
    commands: {
      execute: vi.fn(),
      getSessionScopeKey: () => "session=s1&epoch=e1&request_scope_epoch=r1",
    },
    layout: {
      get: () => ({ activeViewportMainModuleId: "viewport-3d" }),
      setPanelVisible: vi.fn(),
    },
    resources: {
      getRevision: () => null,
      invalidate: mocks.invalidate,
      invalidatePrefix: mocks.invalidatePrefix,
    },
    selection: {
      get: () => null,
      set: vi.fn(),
    },
  }),
}));

vi.mock("@/kernel/resources/useSessionScopedResourceKey", () => ({
  useSessionScopedResourceKey: (unscopedKey: string) => ({
    resourceKey: `session=s1&epoch=e1&request_scope_epoch=r1|${unscopedKey}`,
    sessionIdentity: mocks.sessionIdentity,
  }),
}));

vi.mock("@/kernel/resources/geometryLifecycleResources", () => ({
  publishCommittedSceneResource: mocks.publishCommittedSceneResource,
  resolveMaterialResourceKey: (materialId: string) =>
    MODEL_MATERIAL_PATH.replace("{material_id}", encodeURIComponent(materialId)),
  resolveObjectInteractionResourceKey: (objectId: string, kind: string) =>
    MODEL_OBJECT_INTERACTION_PATH.replace("{object_id}", encodeURIComponent(objectId)).replace(
      "{interaction_kind}",
      kind,
    ),
  useSceneResource: () => ({
    data: mocks.sceneData,
    status: "ready",
    error: null,
    refetch: mocks.sceneRefetch,
  }),
  useMaterialResource: () => ({
    data: null,
    status: "idle",
    error: null,
    refetch: mocks.materialRefetch,
  }),
  useObjectInteractionResource: (
    objectId: string | null,
    kind: string,
    options?: { readonly enabled?: boolean },
  ) => {
    mocks.useObjectInteractionResource(objectId, kind, options);
    return {
      data: null,
      status: "idle",
      error: null,
      refetch: mocks.uniaxialRefetch,
    };
  },
}));

vi.mock("@/kernel/layout/MaterialLibraryDialog", () => ({
  MaterialLibraryDialog: (props: {
    open: boolean;
    onOpenChange: (open: boolean) => void;
    onUseMaterial?: (selection: MaterialCatalogSelection) => Promise<void>;
    modelMaterial?: SceneMaterialResource;
    targetObjectRole?: string | null;
  }) => {
    mocks.lastDialogProps = props;
    return props.open ? <div data-slot="mock-material-library-dialog" /> : null;
  },
}));

import {
  buildBaselineMaterialDraft,
  buildCanonicalElasticityModuleIR,
  buildCanonicalMagnetoelasticModuleIR,
  buildMaterialHeaderFacts,
  buildSessionMaterialOptions,
  buildUniaxialInteractionPayload,
  classifyUniaxialAnisotropyRegime,
  computeAnisotropyFieldTesla,
  computeExchangeLengthMeters,
  ObjectMaterialInspectorPanel,
  orthogonalizeAxisGramSchmidt,
  REFERENCE_MATERIALS_CATALOG,
  resolveMaterialPropertiesFromDraft,
  validateBornCubicStability,
} from "../../inspectors/objects/material";
import { ELECTRON_GAMMA_PER_G } from "../model-roots/SpecInspectorHost";

type TestInputCompat = TestElement & {
  _valueTracker?: { setValue: (next: string) => void };
  _onPropertyChange?: (event: {
    propertyName: string;
    target: TestElement;
    srcElement: TestElement;
  }) => void;
  attachEvent?: (
    name: string,
    fn: (event: {
      propertyName: string;
      target: TestElement;
      srcElement: TestElement;
    }) => void,
  ) => void;
  detachEvent?: () => void;
};

function editTextOrNumberInput(input: TestElement, nextText: string): void {
  const compat = input as TestInputCompat;
  compat.attachEvent ??= (_name, fn) => {
    compat._onPropertyChange = fn;
  };
  compat.detachEvent ??= () => {
    compat._onPropertyChange = undefined;
  };
  input.focus();
  input.dispatchEvent(new TestEvent("focusin", { bubbles: true }));
  const prev = input.value;
  input.value = nextText;
  compat._valueTracker?.setValue(prev);
  if (compat._onPropertyChange) {
    compat._onPropertyChange({
      propertyName: "value",
      target: input,
      srcElement: input,
    });
  } else {
    input.dispatchEvent(new TestEvent("input", { bubbles: true }));
  }
  input.dispatchEvent(new TestEvent("change", { bubbles: true }));
  input.dispatchEvent(new TestEvent("focusout", { bubbles: true }));
}

function makeSelection(objectId = "disk-a"): Selection {
  return {
    kind: "object.material",
    label: "Material",
    moduleSource: "explorer",
    nodeId: `model:object:${objectId}:material`,
    objectId,
    ref: null,
  };
}

const MATERIAL_AUTHORING_SESSION_SCOPE_KEY =
  "session=s1&epoch=e1&request_scope_epoch=r1";

async function seedMaterialAuthoringClientSceneCache(): Promise<string> {
  const actual = await vi.importActual<
    typeof import("@/kernel/resources/geometryLifecycleResources")
  >("@/kernel/resources/geometryLifecycleResources");
  mocks.publishCommittedSceneResource.mockImplementation(actual.publishCommittedSceneResource);
  const runtimeKey = resourceRuntimeKeyForClientScope(
    MATERIAL_AUTHORING_SESSION_SCOPE_KEY + "|" + MODEL_SCENE_PATH,
    "object-material-client",
  );
  sharedResourceRuntimeStore.subscribe(runtimeKey, () => undefined);
  sharedResourceRuntimeStore.updateData(runtimeKey, mocks.sceneData, mocks.sceneData.revision ?? 0);
  return runtimeKey;
}

function assertNoTemplateInvalidationKeys(): void {
  for (const [resourceKey] of mocks.invalidate.mock.calls as [string, unknown][]) {
    expect(resourceKey).not.toBe(MODEL_MATERIAL_PATH);
    expect(resourceKey).not.toBe(MODEL_OBJECT_INTERACTION_PATH);
    expect(resourceKey).not.toContain("{material_id}");
    expect(resourceKey).not.toContain("{object_id}");
    expect(resourceKey).not.toContain("{interaction_kind}");
  }
}

describe("ObjectMaterialSpec (Wave 4 Feature-Parity & Constitutive Authoring)", () => {
  let mounted: ReturnType<typeof mountWave4TestElement> | null = null;

  beforeEach(() => {
    resetSharedResourceRuntimeStoreForTests();
    mocks.publishCommittedSceneResource.mockReset();
    mocks.sceneData = defaultSceneFixture();
    mocks.lastDialogProps = null;
    mocks.sceneLoad.mockImplementation(async () => mocks.sceneData);
    mocks.createMaterial.mockImplementation(async (matId: string, name: string, properties) => ({
      committed_scene: {
        ...mocks.sceneData,
        revision: 22,
        materials: [...(mocks.sceneData.materials ?? []), { id: matId, name, properties }],
      },
      scene_revision: 22,
    }));
    mocks.patchMaterialAsset.mockResolvedValue({
      committed_scene: { ...defaultSceneFixture(), revision: 22 },
      scene_revision: 22,
    });
    mocks.commitTransaction.mockResolvedValue({
      committed_scene: { ...defaultSceneFixture(), revision: 23 },
      scene_revision: 23,
    });
    mocks.patchObjectInteraction.mockResolvedValue({ scene_revision: 24 });
    mocks.patchObject.mockResolvedValue({ ...defaultSceneFixture(), revision: 22 });
  });

  afterEach(() => {
    mounted?.unmount();
    mounted = null;
    resetSharedResourceRuntimeStoreForTests();
    vi.clearAllMocks();
  });

  it("ships 9+ curated reference materials and preserves Ku2, Bk, and nullable vs zero DMI helpers", () => {
    expect(REFERENCE_MATERIALS_CATALOG.length).toBeGreaterThanOrEqual(9);
    const cobalt = REFERENCE_MATERIALS_CATALOG.find((m) => m.id === "preset-cobalt");
    // Cosine convention E_u = -Ku1 cos^2(theta) - Ku2 cos^4(theta) converted from hcp Co sin^2(theta) constants (4.5e5, 1.5e5)
    expect(cobalt?.ku1).toBe(7.5e5);
    expect(cobalt?.ku2).toBe(-1.5e5);

    const payload = buildUniaxialInteractionPayload({
      uniaxialEnabled: true,
      ku1: -2.0e5,
      ku2: 1.5e5,
      uniaxialAxis: [0, 0, 2],
    });
    expect(payload).toEqual({
      enabled: true,
      present: true,
      params: {
        ku1: -2.0e5,
        ku2: 1.5e5,
        axis: [0, 0, 1],
      },
    });

    // Bk = 2 * (Ku1 + 2 * Ku2) / Ms:
    // - with Ku2 = 0: 2 * 4.5e5 / 1.5e6 = 0.6 T
    // - with hcp Co cosine constants (7.5e5, -1.5e5): 2 * (7.5e5 - 3.0e5) / 1.42e6 = 0.6338 T
    expect(computeAnisotropyFieldTesla(1.5e6, 4.5e5)).toBeCloseTo(0.6, 6);
    expect(computeAnisotropyFieldTesla(1.42e6, 7.5e5, -1.5e5)).toBeCloseTo(
      (2 * 4.5e5) / 1.42e6,
      6,
    );
    expect(computeAnisotropyFieldTesla(null, 4.5e5)).toBeNull();
    expect(computeAnisotropyFieldTesla(0, 4.5e5)).toBeNull();

    // Explicit 0 DMI must stay 0 when dindSet/dbulkSet is true, and null when unset
    expect(
      resolveMaterialPropertiesFromDraft({
        msSet: false,
        ms: 8e5,
        aexSet: false,
        aex: 13e-12,
        alpha: 0.01,
        dindSet: true,
        dind: 0,
        dbulkSet: true,
        dbulk: 0,
      }),
    ).toEqual({
      Ms: null,
      Aex: null,
      alpha: 0.01,
      Dind: 0,
      Dbulk: 0,
    });

    // Cosine convention E(θ) = -Ku1 cos²θ - Ku2 cos⁴θ (docs/physics/fem_anisotropy_uniaxial.md):
    // Case 1: Ku1 = -2e5, Ku2 = +1.5e5 => Ku2 > 0, Ku1 + Ku2 = -0.5e5 < 0 => Easy plane (NOT easy cone!)
    const easyPlaneRegime = classifyUniaxialAnisotropyRegime(-2.0e5, 1.5e5);
    expect(easyPlaneRegime.label).toBe("Easy plane");
    expect(easyPlaneRegime.coneAngleDeg).toBeNull();

    // Case 2: Ku1 = +1e5, Ku2 = -1.5e5 => Ku2 < 0, c² = -Ku1/(2 Ku2) = 1/3 => Easy cone 54.7°!
    const easyConeRegime = classifyUniaxialAnisotropyRegime(1.0e5, -1.5e5);
    expect(easyConeRegime.label).toContain("Easy cone");
    expect(easyConeRegime.label).toContain("54.7°");
    expect(easyConeRegime.coneAngleDeg).toBeCloseTo(54.7356, 2);

    // Case 3: Easy axis and isotropic
    expect(classifyUniaxialAnisotropyRegime(4.5e5, 1.5e5)).toEqual({
      label: "Easy axis",
      coneAngleDeg: null,
    });
    expect(classifyUniaxialAnisotropyRegime(0, 0).label).toContain("Isotropic");

    const lex = computeExchangeLengthMeters(8.0e5, 13e-12);
    expect((lex ?? 0) * 1e9).toBeCloseTo(5.6858, 2);

    const ortho = orthogonalizeAxisGramSchmidt([1, 0, 0], [0.5, 0.5, 0]);
    expect(ortho[0]).toBeCloseTo(0, 6);
    expect(ortho[1]).toBeCloseTo(1, 6);
    expect(validateBornCubicStability(210e9, 250e9, 80e9)).toMatch(/C11 - C12 > 0/);
    expect(validateBornCubicStability(210e9, 130e9, 80e9)).toBeNull();
  });

  it("renders Ku2, Bk readout, shared-material warning, and commits Cobalt preset with Ku2 & constitutive properties via Apply", async () => {
    const sceneRuntimeKey = await seedMaterialAuthoringClientSceneCache();
    mounted = mountWave4TestElement(
      <ObjectMaterialInspectorPanel selection={makeSelection("disk-a")} />,
    );

    expect(mounted.host.textContent).toContain("First-order uniaxial constant");
    expect(mounted.host.textContent).toContain("Second-order uniaxial constant");
    expect(mounted.host.textContent).toContain(
      "Anisotropy field (Bk = 2\u00b7(Ku1 + 2\u00b7Ku2)/Ms)",
    );
    // Bk = 2 * (-2.0e5 + 2 * 1.5e5) / 1.42e6 = +0.1408 T (+140.8 mT)
    expect(mounted.host.textContent).toContain("140.8 mT");
    // Cosine convention: Ku1 = -2e5, Ku2 = +1.5e5 => Easy plane (NOT easy cone)
    expect(mounted.host.textContent).toContain("Easy plane");
    expect(mounted.host.textContent).toContain("Shared across 2 objects");
    expect(findElements(mounted.host, (el) => el.tagName === "SELECT")).toHaveLength(0);

    const assignFromLibraryBtn = findElement(
      mounted.host,
      (el) =>
        el.tagName === "BUTTON" &&
        Boolean(el.textContent?.includes("Assign from Library")),
    );
    act(() => {
      assignFromLibraryBtn?.dispatchEvent(new TestEvent("click", { bubbles: true }));
    });

    const cobaltBtn = findElement(
      mounted.host,
      (el) => el.getAttribute("data-preset-id") === "preset-cobalt",
    );
    act(() => {
      cobaltBtn?.dispatchEvent(new TestEvent("click", { bubbles: true }));
    });
    // Reference material shadcn Dialog must auto-close after selecting a preset
    expect(
      findElements(
        mounted.host,
        (el) => el.getAttribute("data-slot") === "reference-materials-popover",
      ),
    ).toHaveLength(0);

    const applyBtn = findElement(
      mounted.host,
      (el) => el.tagName === "BUTTON" && Boolean(el.textContent?.includes("Apply")),
    );
    await act(async () => {
      applyBtn?.dispatchEvent(new TestEvent("click", { bubbles: true }));
    });

    // M8: Cobalt preset (new material + object assignment + uniaxial Ku1/Ku2 + constitutive study)
    // must commit in ONE single atomic commitTransaction(merge_patch) call (no multi-revision drift!).
    expect(mocks.createMaterial).not.toHaveBeenCalled();
    expect(mocks.patchObjectInteraction).not.toHaveBeenCalled();
    expect(mocks.commitTransaction).toHaveBeenCalledTimes(1);
    expect(mocks.commitTransaction).toHaveBeenCalledWith(
      expect.objectContaining({
        base_revision: 21,
        kind: "merge_patch",
        merge_patch: expect.objectContaining({
          materials: expect.arrayContaining([
            expect.objectContaining({
              name: "Cobalt (hcp Co)",
              properties: expect.objectContaining({
                Ms: 1.42e6,
                Aex: 30e-12,
                alpha: 0.01,
              }),
            }),
          ]),
          objects: expect.arrayContaining([
            expect.objectContaining({
              id: "disk-a",
              physics_stack: expect.arrayContaining([
                expect.objectContaining({
                  kind: "uniaxial_anisotropy",
                  enabled: true,
                  params: expect.objectContaining({
                    ku1: 7.5e5,
                    ku2: -1.5e5,
                  }),
                }),
              ]),
            }),
          ]),
          study: expect.objectContaining({
            solver: { gamma: String(2.18 * ELECTRON_GAMMA_PER_G) },
          }),
        }),
      }),
      { sessionScopeKey: "session=s1&epoch=e1&request_scope_epoch=r1" },
    );
    expect(mocks.historyRecord).toHaveBeenCalledTimes(1);
    expect(sharedResourceRuntimeStore.getSnapshot<SceneResource>(sceneRuntimeKey).data?.revision).toBe(23);
    assertNoTemplateInvalidationKeys();
  });

  it("edits Ms + Ku1 on an already-assigned material in a single atomic commitTransaction while preserving Ku2 = 150 kJ/m³", async () => {
    mocks.commitTransaction.mockResolvedValueOnce({
      committed_scene: { ...defaultSceneFixture(), revision: 22 },
      scene_revision: 22,
    });
    mounted = mountWave4TestElement(
      <ObjectMaterialInspectorPanel selection={makeSelection("disk-a")} />,
    );

    const msRow = findElement(
      mounted.host,
      (el) => el.getAttribute("data-row") === "ms",
      "Ms row",
    );
    const msInput = findElement(
      msRow,
      (el) => el.tagName === "INPUT" && el.getAttribute("data-slot") === "input-group-control",
      "Ms quantity input",
    );
    const ku1Row = findElement(
      mounted.host,
      (el) => el.getAttribute("data-row") === "ku1",
      "Ku1 row",
    );
    const ku1Input = findElement(
      ku1Row,
      (el) => el.tagName === "INPUT" && el.getAttribute("data-slot") === "input-group-control",
      "Ku1 quantity input",
    );

    act(() => {
      editTextOrNumberInput(msInput, "1500");
      editTextOrNumberInput(ku1Input, "-250");
    });

    const applyBtn = findElement(
      mounted.host,
      (el) => el.tagName === "BUTTON" && Boolean(el.textContent?.includes("Apply")),
    );
    await act(async () => {
      applyBtn?.dispatchEvent(new TestEvent("click", { bubbles: true }));
    });

    expect(mocks.createMaterial).not.toHaveBeenCalled();
    expect(mocks.patchMaterialAsset).not.toHaveBeenCalled();
    expect(mocks.patchObjectInteraction).not.toHaveBeenCalled();
    expect(mocks.commitTransaction).toHaveBeenCalledTimes(1);
    expect(mocks.commitTransaction).toHaveBeenCalledWith(
      expect.objectContaining({
        base_revision: 21,
        kind: "merge_patch",
        merge_patch: expect.objectContaining({
          materials: expect.arrayContaining([
            expect.objectContaining({
              id: "shared-co",
              name: "Cobalt Film",
              properties: expect.objectContaining({
                Ms: 1.5e6,
                Aex: 30e-12,
                alpha: 0.01,
                Dind: null,
                Dbulk: null,
              }),
            }),
          ]),
          objects: expect.arrayContaining([
            expect.objectContaining({
              id: "disk-a",
              material_ref: "shared-co",
              physics_stack: expect.arrayContaining([
                expect.objectContaining({
                  kind: "uniaxial_anisotropy",
                  enabled: true,
                  params: {
                    ku1: -2.5e5,
                    ku2: 1.5e5,
                    axis: [0, 0, 1],
                  },
                }),
              ]),
            }),
          ]),
        }),
      }),
      { sessionScopeKey: "session=s1&epoch=e1&request_scope_epoch=r1" },
    );
    expect(mocks.invalidate).toHaveBeenCalledWith(
      "/v2/sessions/current/model/materials/shared-co",
      22,
    );
    expect(mocks.invalidate).toHaveBeenCalledWith(
      "/v2/sessions/current/model/objects/disk-a/interactions/uniaxial_anisotropy",
      22,
    );
    expect(mocks.invalidate).toHaveBeenCalledWith(MODEL_SCENE_PATH, 22);
    assertNoTemplateInvalidationKeys();
  });

  it("persists all 10 extended controls (gamma, landeG, Sync γ, sigma, density, magnetoelasticEnabled, b1, b2, c11, c12, c44) and hydrates them back", async () => {
    mounted = mountWave4TestElement(
      <ObjectMaterialInspectorPanel selection={makeSelection("disk-a")} />,
    );

    // Open Section 5 ("Electrical, mechanical & magnetoelastic") if collapsed
    const transportTrigger = findElement(
      mounted.host,
      (el) =>
        el.tagName === "BUTTON" &&
        Boolean(el.textContent?.includes("Electrical, mechanical & magnetoelastic")),
    );
    if (transportTrigger?.getAttribute("aria-expanded") === "false") {
      act(() => {
        transportTrigger.dispatchEvent(new TestEvent("click", { bubbles: true }));
      });
    }

    // 1. Edit landeG to 2.25 and click "Sync γ from Landé g"
    const landeRow = findElement(
      mounted.host,
      (el) => el.getAttribute("data-row") === "landeG",
      "landeG row",
    );
    const landeInput = findElement(
      landeRow,
      (el) => el.tagName === "INPUT",
      "landeG input",
    );
    act(() => {
      editTextOrNumberInput(landeInput, "2.25");
    });

    const syncGammaBtn = findElement(
      mounted.host,
      (el) =>
        el.tagName === "BUTTON" && Boolean(el.textContent?.includes("Sync \u03b3 from Land\u00e9 g")),
      "Sync gamma button",
    );
    act(() => {
      syncGammaBtn.dispatchEvent(new TestEvent("click", { bubbles: true }));
    });

    // 2. Edit sigma (MS/m -> 9.5e6 S/m) and density (kg/m^3 -> 8920)
    const sigmaInput = findElement(
      findElement(mounted.host, (el) => el.getAttribute("data-row") === "sigma", "sigma row"),
      (el) => el.tagName === "INPUT",
      "sigma input",
    );
    const densityInput = findElement(
      findElement(mounted.host, (el) => el.getAttribute("data-row") === "density", "density row"),
      (el) => el.tagName === "INPUT",
      "density input",
    );
    act(() => {
      editTextOrNumberInput(sigmaInput, "9.5");
      editTextOrNumberInput(densityInput, "8920");
    });

    // 3. Toggle magnetoelasticEnabled ON and edit b1, b2, c11, c12, c44
    const meSwitch = findElement(
      findElement(
        mounted.host,
        (el) => el.getAttribute("data-row") === "magnetoelasticEnabled",
        "magnetoelasticEnabled row",
      ),
      (el) => el.getAttribute("role") === "switch",
      "magnetoelastic switch",
    );
    act(() => {
      meSwitch.dispatchEvent(new TestEvent("click", { bubbles: true }));
    });

    const editQtyRow = (rowKey: string, text: string) => {
      const row = findElement(
        mounted!.host,
        (el) => el.getAttribute("data-row") === rowKey,
        `${rowKey} row`,
      );
      const inp = findElement(row, (el) => el.tagName === "INPUT", `${rowKey} input`);
      editTextOrNumberInput(inp, text);
    };

    act(() => {
      editQtyRow("b1", "-15");
      editQtyRow("b2", "-6.5");
      editQtyRow("c11", "240");
      editQtyRow("c12", "140");
      editQtyRow("c44", "95");
    });

    const applyBtn = findElement(
      mounted.host,
      (el) => el.tagName === "BUTTON" && Boolean(el.textContent?.includes("Apply")),
    );
    await act(async () => {
      applyBtn?.dispatchEvent(new TestEvent("click", { bubbles: true }));
    });

    const expectedGamma = 2.25 * ELECTRON_GAMMA_PER_G;
    expect(mocks.commitTransaction).toHaveBeenCalledTimes(1);
    expect(mocks.commitTransaction).toHaveBeenCalledWith(
      {
        base_revision: 21,
        kind: "merge_patch",
        merge_patch: {
          materials: [
            expect.objectContaining({
              id: "shared-co",
              material_class: "magnetoelastic",
              name: "Cobalt Film",
              properties: expect.objectContaining({
                Ms: 1.42e6,
                Aex: 30e-12,
                alpha: 0.01,
                density_kg_m3: 8920,
                elastic_symmetry: "cubic",
                c11_pa: 240e9,
                c12_pa: 140e9,
                c44_pa: 95e9,
                magnetoelastic_kind: "cubic",
                b1_j_m3: -15e6,
                b2_j_m3: -6.5e6,
                anisotropy_reference: "stress_free",
                include_lattice_rotation: true,
              }),
            }),
          ],
          elasticity_modules: [
            {
              id: "disk-a_elasticity",
              object_id: "disk-a",
              density_kg_m3: 8920,
              stiffness: {
                symmetry: "cubic",
                c11_pa: 240e9,
                c12_pa: 140e9,
                c44_pa: 95e9,
              },
              damping: { kind: "none" },
              thermal_bath_enabled: false,
            },
          ],
          magnetoelastic_modules: [
            {
              id: "disk-a_magnetoelastic",
              object_id: "disk-a",
              law: {
                kind: "cubic",
                name: "disk-a_mel",
                b1: -15e6,
                b2: -6.5e6,
              },
              include_lattice_rotation: true,
              include_shape_rotation: false,
              include_barnett_gyromagnetic: false,
              anisotropy_reference: "stress_free",
              shape_normal: [0, 0, 1],
            },
          ],
          objects: expect.arrayContaining([
            expect.objectContaining({
              id: "disk-a",
              physics_stack: expect.arrayContaining([
                expect.objectContaining({
                  kind: "elasticity",
                  enabled: true,
                  params: expect.objectContaining({
                    object_id: "disk-a",
                    density_kg_m3: 8920,
                  }),
                }),
                expect.objectContaining({
                  kind: "magnetoelastic",
                  enabled: true,
                  params: expect.objectContaining({
                    object_id: "disk-a",
                    law: expect.objectContaining({
                      kind: "cubic",
                      b1: -15e6,
                      b2: -6.5e6,
                    }),
                  }),
                }),
              ]),
            }),
          ]),
          study: {
            solver: { gamma: String(expectedGamma) },
            visualization_hint: {
              material_constitutive: {
                "shared-co": {
                  gamma: expectedGamma,
                  lande_g: 2.25,
                  conductivity: 9.5e6,
                  density: 8920,
                  magnetoelastic: {
                    enabled: true,
                    b1: -15e6,
                    b2: -6.5e6,
                    c11: 240e9,
                    c12: 140e9,
                    c44: 95e9,
                  },
                },
              },
            },
          },
        },
      },
      { sessionScopeKey: "session=s1&epoch=e1&request_scope_epoch=r1" },
    );
    expect(mocks.invalidate).toHaveBeenCalledWith(
      "/v2/sessions/current/model/objects/disk-a/interactions/elasticity",
      23,
    );
    expect(mocks.invalidate).toHaveBeenCalledWith(
      "/v2/sessions/current/model/objects/disk-a/interactions/magnetoelastic",
      23,
    );

    // Verify round-trip hydration from committed scene
    mounted.unmount();
    mocks.sceneData = {
      ...defaultSceneFixture(),
      revision: 23,
      study: {
        solver: { gamma: String(expectedGamma) },
        visualization_hint: {
          material_constitutive: {
            "shared-co": {
              gamma: expectedGamma,
              lande_g: 2.25,
              conductivity: 9.5e6,
              density: 8920,
              magnetoelastic: {
                enabled: true,
                b1: -15e6,
                b2: -6.5e6,
                c11: 240e9,
                c12: 140e9,
                c44: 95e9,
              },
            },
          },
        },
      },
    };
    mounted = mountWave4TestElement(
      <ObjectMaterialInspectorPanel selection={makeSelection("disk-a")} />,
    );
    expect(mounted.host.textContent).toContain("\u03c3 = 9.50 MS/m \u00b7 \u03c1 = 8920 kg/m\u00b3");
  });

  it("wires MaterialLibraryDialog with modelMaterial and onUseMaterial (with provenance, history, and invalidation)", async () => {
    const sceneRuntimeKey = await seedMaterialAuthoringClientSceneCache();
    mounted = mountWave4TestElement(
      <ObjectMaterialInspectorPanel selection={makeSelection("disk-a")} />,
    );

    expect(mocks.lastDialogProps).not.toBeNull();
    expect(mocks.lastDialogProps?.modelMaterial).toEqual(
      expect.objectContaining({
        id: "shared-co",
        name: "Cobalt Film",
      }),
    );
    expect(typeof mocks.lastDialogProps?.onUseMaterial).toBe("function");

    const catalogEntry: MaterialLibraryEntryResource = {
      id: "builtin:permalloy",
      revision: 4,
      name: "Permalloy Ni80Fe20",
      kind: "builtin",
      summary: "Seed Permalloy",
      properties: { Ms: 8e5, Aex: 1.3e-11, alpha: 0.008, Dind: 0, Dbulk: null },
      references: [
        {
          label: "Py reference",
          url: "https://doi.org/10.1063/1.3072096",
          citation: null,
        },
      ],
      source: null,
    };

    await act(async () => {
      await mocks.lastDialogProps?.onUseMaterial?.(catalogEntry);
    });

    expect(mocks.createMaterial).toHaveBeenCalledTimes(1);
    const [createdId, createdName, createdProps, createdRefs, writeOpts, assetMeta] =
      mocks.createMaterial.mock.calls[0] as [
        string,
        string,
        unknown,
        unknown,
        unknown,
        unknown,
      ];
    expect(createdId).toMatch(/^mat:/);
    expect(createdName).toBe("Permalloy Ni80Fe20");
    expect(createdProps).toEqual({
      Ms: 8e5,
      Aex: 1.3e-11,
      alpha: 0.008,
      Dind: 0,
      Dbulk: null,
    });
    expect(createdRefs).toEqual([
      {
        label: "Py reference",
        url: "https://doi.org/10.1063/1.3072096",
        citation: null,
      },
    ]);
    expect(writeOpts).toEqual({ baseRevision: 21, sessionScopeKey: "session=s1&epoch=e1&request_scope_epoch=r1" });
    expect(assetMeta).toEqual({
      assignToObjectId: "disk-a",
      source: expect.objectContaining({
        catalog_id: "builtin:permalloy",
        catalog_revision: 4,
        kind: "builtin",
        name: "Permalloy Ni80Fe20",
      }),
    });
    expect(mocks.historyRecord).toHaveBeenCalledTimes(1);
    expect(sharedResourceRuntimeStore.getSnapshot<SceneResource>(sceneRuntimeKey).data).toEqual(
      expect.objectContaining({ revision: 22, materials: expect.arrayContaining([expect.objectContaining({ id: createdId })]) }),
    );
    expect(mocks.invalidate).toHaveBeenCalledWith(
      `/v2/sessions/current/model/materials/${encodeURIComponent(createdId)}`,
      22,
    );
    assertNoTemplateInvalidationKeys();
  });

  it("unassigns material via patchObject(material_ref: null) when Unassigned is selected on an assigned object", async () => {
    mounted = mountWave4TestElement(
      <ObjectMaterialInspectorPanel selection={makeSelection("disk-a")} />,
    );

    const unassignedItem = findElement(
      mounted.host,
      (el) =>
        el.getAttribute("data-select-item-value") !== null &&
        Boolean(el.textContent?.trim() === "Unassigned"),
      "Unassigned select item",
    );
    act(() => {
      unassignedItem.dispatchEvent(new TestEvent("click", { bubbles: true }));
    });

    const applyBtn = findElement(
      mounted.host,
      (el) => el.tagName === "BUTTON" && Boolean(el.textContent?.includes("Apply")),
    );
    await act(async () => {
      applyBtn?.dispatchEvent(new TestEvent("click", { bubbles: true }));
    });

    expect(mocks.createMaterial).not.toHaveBeenCalled();
    expect(mocks.patchMaterialAsset).not.toHaveBeenCalled();
    expect(mocks.patchObject).toHaveBeenCalledTimes(1);
    expect(mocks.patchObject).toHaveBeenCalledWith(
      "disk-a",
      { base_revision: 21, material_ref: null },
      { sessionScopeKey: "session=s1&epoch=e1&request_scope_epoch=r1" },
    );
    expect(mocks.historyRecord).toHaveBeenCalledTimes(1);
    assertNoTemplateInvalidationKeys();
  });

  it("preserves source & references provenance on Duplicate & Unlink and renders Material Source + Changes from Source readouts", async () => {
    mounted = mountWave4TestElement(
      <ObjectMaterialInspectorPanel selection={makeSelection("disk-a")} />,
    );

    // Source has Ms = 1.4e6, while model material has Ms = 1.42e6 -> Modified in model!
    expect(mounted.host.textContent).toContain("Material Source");
    expect(mounted.host.textContent).toContain("Modified in model");
    expect(mounted.host.textContent).toContain("Cobalt \u00b7 revision 3");
    expect(mounted.host.textContent).toContain("Built-in");
    expect(mounted.host.textContent).toContain("Ms: 1400000 \u2192 1420000 A/m");
    expect(mounted.host.textContent).toContain("J. Appl. Phys. 32, 344S (1961)");

    const dupBtn = findElement(
      mounted.host,
      (el) =>
        el.tagName === "BUTTON" && Boolean(el.textContent?.includes("Duplicate to unlink")),
      "Duplicate to unlink button",
    );
    await act(async () => {
      dupBtn.dispatchEvent(new TestEvent("click", { bubbles: true }));
    });

    expect(mocks.createMaterial).not.toHaveBeenCalled();
    expect(mocks.commitTransaction).toHaveBeenCalledTimes(1);
    expect(mocks.commitTransaction).toHaveBeenCalledWith(
      expect.objectContaining({
        base_revision: 21,
        kind: "merge_patch",
        merge_patch: expect.objectContaining({
          materials: expect.arrayContaining([
            expect.objectContaining({
              name: "Cobalt Film copy",
              references: [
                {
                  label: "Co reference",
                  url: "https://doi.org/10.1063/1.1724669",
                  citation: "J. Appl. Phys. 32, 344S (1961)",
                },
              ],
              source: expect.objectContaining({
                catalog_id: "builtin:cobalt",
                catalog_revision: 3,
                kind: "builtin",
              }),
            }),
          ]),
          objects: expect.arrayContaining([
            expect.objectContaining({
              id: "disk-a",
              material_ref: expect.stringMatching(/^mat:/),
            }),
          ]),
        }),
      }),
      { sessionScopeKey: "session=s1&epoch=e1&request_scope_epoch=r1" },
    );
    expect(mocks.historyRecord).toHaveBeenCalledTimes(1);
    assertNoTemplateInvalidationKeys();
  });

  it("supports custom New material ID on unassigned objects and preserves explicit 0 DMI vs unset null", async () => {
    mocks.sceneData = {
      revision: 30,
      materials: [],
      objects: [
        {
          id: "wire-1",
          name: "Spin Wire",
          role: "magnet",
          material_ref: "",
        },
      ],
    };
    mocks.createMaterial.mockResolvedValueOnce({
      committed_scene: { ...mocks.sceneData, revision: 31 },
      scene_revision: 31,
    });

    mounted = mountWave4TestElement(
      <ObjectMaterialInspectorPanel selection={makeSelection("wire-1")} />,
    );

    // Custom New material ID input is rendered and editable
    const newIdRow = findElement(
      mounted.host,
      (el) => el.getAttribute("data-row") === "newMaterialId",
      "New material ID row",
    );
    const newIdInput = findElement(
      newIdRow,
      (el) => el.tagName === "INPUT",
      "New material ID input",
    );
    expect(newIdInput.value).toBe("mat:spin-wire");

    // Open Section 4 ("Cubic anisotropy & chiral DMI") and toggle dindSet ON (keeping dind = 0!)
    const dmiTrigger = findElement(
      mounted.host,
      (el) =>
        el.tagName === "BUTTON" &&
        Boolean(el.textContent?.includes("Cubic anisotropy & chiral DMI")),
    );
    if (dmiTrigger?.getAttribute("aria-expanded") === "false") {
      act(() => {
        dmiTrigger.dispatchEvent(new TestEvent("click", { bubbles: true }));
      });
    }

    const dindSetSwitch = findElement(
      findElement(
        mounted.host,
        (el) => el.getAttribute("data-row") === "dindSet",
        "dindSet row",
      ),
      (el) => el.getAttribute("role") === "switch",
      "dindSet switch",
    );

    act(() => {
      editTextOrNumberInput(newIdInput, "mat:custom-wire-yig");
      dindSetSwitch.dispatchEvent(new TestEvent("click", { bubbles: true }));
    });

    const applyBtn = findElement(
      mounted.host,
      (el) => el.tagName === "BUTTON" && Boolean(el.textContent?.includes("Apply")),
    );
    await act(async () => {
      applyBtn?.dispatchEvent(new TestEvent("click", { bubbles: true }));
    });

    expect(mocks.createMaterial).toHaveBeenCalledTimes(1);
    expect(mocks.createMaterial).toHaveBeenCalledWith(
      "mat:custom-wire-yig",
      expect.any(String),
      expect.objectContaining({
        Ms: 8e5,
        Aex: 13e-12,
        Dind: 0, // Explicit 0 DMI preserved as numeric 0!
        Dbulk: null, // Unset DMI remains null!
      }),
      [],
      { baseRevision: 30, sessionScopeKey: "session=s1&epoch=e1&request_scope_epoch=r1" },
      { assignToObjectId: "wire-1" },
    );
  });

  it("surfaces HTTP 409 revision conflict notice and Refresh & Rebase action cleanly", async () => {
    mocks.patchMaterialAsset.mockRejectedValueOnce(
      new ControlRoomApiError("scene revision mismatch: base=21, current=25", {
        code: "revision_conflict",
        status: 409,
      }),
    );

    mounted = mountWave4TestElement(
      <ObjectMaterialInspectorPanel selection={makeSelection("disk-a")} />,
    );

    const alphaInput = findElement(
      findElement(mounted.host, (el) => el.getAttribute("data-row") === "alpha", "alpha row"),
      (el) => el.tagName === "INPUT",
      "alpha input",
    );
    act(() => {
      editTextOrNumberInput(alphaInput, "0.02");
    });

    const applyBtn = findElement(
      mounted.host,
      (el) => el.tagName === "BUTTON" && Boolean(el.textContent?.includes("Apply")),
    );
    await act(async () => {
      applyBtn?.dispatchEvent(new TestEvent("click", { bubbles: true }));
    });

    expect(mounted.host.textContent).toContain("Scene revision conflict (HTTP 409)");
    expect(mocks.sceneRefetch).toHaveBeenCalled();

    const rebaseBtn = findElement(
      mounted.host,
      (el) => el.tagName === "BUTTON" && Boolean(el.textContent?.includes("Refresh & Rebase")),
      "Refresh & Rebase button",
    );
    act(() => {
      rebaseBtn.dispatchEvent(new TestEvent("click", { bubbles: true }));
    });
    expect(mounted.host.textContent).not.toContain("Scene revision conflict (HTTP 409)");
  });

  it("recovers cleanly via Retry Assignment when MaterialAssignmentAfterCreateError occurs after createMaterial", async () => {
    mocks.sceneData = {
      revision: 40,
      materials: [],
      objects: [
        {
          id: "cu-line-1",
          name: "Copper Strip",
          role: "conductor",
          material_ref: "",
        },
      ],
    };

    const createdScene = {
      revision: 41,
      materials: [
        {
          id: "mat:copper-strip",
          name: "Copper Strip Material",
          properties: { Ms: null, Aex: null, alpha: 0.008, Dind: null, Dbulk: null },
        },
      ],
      objects: mocks.sceneData.objects,
    };

    mocks.createMaterial.mockResolvedValueOnce({
      committed_scene: createdScene,
      scene_revision: 41,
    });
    mocks.patchObject
      .mockRejectedValueOnce(
        new ControlRoomApiError("scene revision conflict during assignment", {
          code: "revision_conflict",
          status: 409,
        }),
      )
      .mockResolvedValueOnce({
        ...createdScene,
        revision: 42,
        objects: [
          {
            id: "cu-line-1",
            name: "Copper Strip",
            role: "conductor",
            material_ref: "mat:copper-strip",
          },
        ],
      });

    mounted = mountWave4TestElement(
      <ObjectMaterialInspectorPanel selection={makeSelection("cu-line-1")} />,
    );

    const catalogEntry: MaterialLibraryEntryResource = {
      id: "builtin:copper",
      revision: 1,
      name: "Copper Strip Material",
      kind: "builtin",
      summary: "Seed Copper",
      properties: { Ms: null, Aex: null, alpha: 0.008, Dind: null, Dbulk: null },
      references: [],
      source: null,
    };

    await act(async () => {
      await expect(
        mocks.lastDialogProps?.onUseMaterial?.(catalogEntry),
      ).rejects.toThrow(/conflict|assign/i);
    });

    // Partial failure surfaced with Retry Assignment quick-fix
    expect(mocks.createMaterial).toHaveBeenCalledTimes(1);
    expect(mocks.patchObject).toHaveBeenCalledTimes(1);
    expect(mounted.host.textContent).toContain("Retry Assignment");

    const createdMatId = (mocks.createMaterial.mock.calls[0] as [string])[0];
    // Advance scene revision and click Retry Assignment -> assigns created material without crashing!
    mocks.sceneData = {
      ...createdScene,
      materials: [{ ...createdScene.materials[0]!, id: createdMatId }],
    };
    const retryBtn = findElement(
      mounted.host,
      (el) => el.tagName === "BUTTON" && Boolean(el.textContent?.includes("Retry Assignment")),
      "Retry Assignment button",
    );
    await act(async () => {
      retryBtn.dispatchEvent(new TestEvent("click", { bubbles: true }));
    });

    expect(mocks.patchObject).toHaveBeenCalledTimes(2);
    expect(mocks.patchObject).toHaveBeenLastCalledWith(
      "cu-line-1",
      { base_revision: 41, material_ref: createdMatId },
      { sessionScopeKey: "session=s1&epoch=e1&request_scope_epoch=r1" },
    );
    expect(mounted.host.textContent).not.toContain("Retry Assignment");
    assertNoTemplateInvalidationKeys();
  });

  it("renders Easy cone 54.7° for Ku1 = +1e5, Ku2 = -1.5e5 and commits explicit opt-in physics activation atomically without empty catch", async () => {
    mocks.sceneData = {
      ...defaultSceneFixture(),
      study: { demag_enabled: false, exchange_enabled: false },
      objects: [
        {
          id: "disk-a",
          name: "Disk A",
          role: "magnet",
          material_ref: "shared-co",
          physics_stack: [
            {
              kind: "uniaxial_anisotropy",
              enabled: true,
              params: { ku1: 1.0e5, ku2: -1.5e5, axis: [0, 0, 1] },
            },
          ],
        },
      ],
    };

    mounted = mountWave4TestElement(
      <ObjectMaterialInspectorPanel selection={makeSelection("disk-a")} />,
    );

    // Cosine convention Easy cone 54.7° displayed in UI
    expect(mounted.host.textContent).toContain("Easy cone (\u03b8 = 54.7\u00b0)");
    // Explicit opt-in switch defaults OFF and lists pending physics modules
    const optInRow = findElement(
      mounted.host,
      (el) => el.getAttribute("data-row") === "activateRequiredPhysics",
      "activateRequiredPhysics row",
    );
    const optInSwitch = findElement(
      optInRow,
      (el) => el.getAttribute("role") === "switch",
      "activateRequiredPhysics switch",
    );
    expect(optInSwitch.getAttribute("aria-checked")).toBe("false");
    expect(mounted.host.textContent).toContain(
      "Also enable required physics modules on Apply",
    );
    expect(mounted.host.textContent).toContain("Exchange");
    expect(mounted.host.textContent).toContain("Demag");

    // 1. With opt-in OFF (default), editing alpha and clicking Apply must NOT activate exchange or study demag
    const alphaInput = findElement(
      findElement(
        mounted.host,
        (el) => el.getAttribute("data-row") === "alpha",
        "alpha row",
      ),
      (el) => el.tagName === "INPUT",
      "alpha input",
    );
    act(() => {
      editTextOrNumberInput(alphaInput, "0.015");
    });
    const applyBtn = findElement(
      mounted.host,
      (el) => el.tagName === "BUTTON" && Boolean(el.textContent?.includes("Apply")),
    );
    await act(async () => {
      applyBtn?.dispatchEvent(new TestEvent("click", { bubbles: true }));
    });
    expect(mocks.patchMaterialAsset).toHaveBeenCalledTimes(1);
    expect(mocks.patchObjectInteraction).not.toHaveBeenCalled();
    expect(mocks.commitTransaction).not.toHaveBeenCalled();

    // 2. Toggle explicit opt-in ON -> M8 consolidates object physics_stack (exchange) + study flags
    //    into ONE single atomic commitTransaction call (all-or-nothing error safety!).
    mocks.commitTransaction.mockRejectedValueOnce(
      new Error("Exchange interaction rejected by active lane"),
    );
    act(() => {
      optInSwitch.dispatchEvent(new TestEvent("click", { bubbles: true }));
    });
    expect(optInSwitch.getAttribute("aria-checked")).toBe("true");
    await act(async () => {
      applyBtn?.dispatchEvent(new TestEvent("click", { bubbles: true }));
    });

    expect(mocks.patchObjectInteraction).not.toHaveBeenCalled();
    expect(mocks.commitTransaction).toHaveBeenCalledTimes(1);
    expect(mocks.commitTransaction).toHaveBeenCalledWith(
      expect.objectContaining({
        base_revision: 21,
        kind: "merge_patch",
        merge_patch: expect.objectContaining({
          objects: expect.arrayContaining([
            expect.objectContaining({
              id: "disk-a",
              physics_stack: expect.arrayContaining([
                expect.objectContaining({
                  kind: "exchange",
                  enabled: true,
                }),
              ]),
            }),
          ]),
          study: {
            demag_enabled: true,
            exchange_enabled: true,
          },
        }),
      }),
      { sessionScopeKey: "session=s1&epoch=e1&request_scope_epoch=r1" },
    );
    // Error is surfaced clearly (never swallowed) and zero partial mutations were sent.
    expect(mounted.host.textContent).toContain(
      "Exchange interaction rejected by active lane",
    );

    // 3. Retry once backend accepts -> succeeds atomically in a single revision bump!
    mocks.commitTransaction.mockResolvedValueOnce({
      committed_scene: { ...mocks.sceneData, revision: 22 },
      scene_revision: 22,
    });
    await act(async () => {
      applyBtn?.dispatchEvent(new TestEvent("click", { bubbles: true }));
    });
    expect(mocks.commitTransaction).toHaveBeenCalledTimes(2);
    expect(mocks.invalidate).toHaveBeenCalledWith(
      "/v2/sessions/current/model/objects/disk-a/interactions/exchange",
      22,
    );
    assertNoTemplateInvalidationKeys();
  });

  it("renders pure elastic inspector for role === 'solid', hides magnetic sections, switches symmetries, and commits canonical elasticity_modules", async () => {
    mocks.sceneData = {
      revision: 50,
      materials: [
        {
          id: "mat:ggg",
          material_class: "elastic_solid",
          name: "GGG Substrate",
          properties: {
            Ms: null,
            Aex: null,
            Dind: null,
            Dbulk: null,
            density_kg_m3: 7080,
            elastic_symmetry: "cubic",
            c11_pa: 285.7e9,
            c12_pa: 114.9e9,
            c44_pa: 90.2e9,
          },
        },
      ],
      elasticity_modules: [
        {
          id: "sub-1_elasticity",
          object_id: "sub-1",
          density_kg_m3: 7080,
          stiffness: {
            symmetry: "cubic",
            c11_pa: 285.7e9,
            c12_pa: 114.9e9,
            c44_pa: 90.2e9,
          },
          damping: { kind: "none" },
          thermal_bath_enabled: false,
        },
      ],
      objects: [
        {
          id: "sub-1",
          name: "GGG Wafer",
          role: "solid",
          material_ref: "mat:ggg",
        },
      ],
    };

    mounted = mountWave4TestElement(
      <ObjectMaterialInspectorPanel selection={makeSelection("sub-1")} />,
    );

    // NonMagneticSolid hides magnetic sections and promotes Mechanical & elasticity + elastic header facts
    expect(mounted.host.textContent).not.toContain("Intrinsic magnetization, exchange & damping");
    expect(mounted.host.textContent).not.toContain("Uniaxial magnetocrystalline anisotropy");
    expect(mounted.host.textContent).not.toContain("Cubic anisotropy & chiral DMI");
    expect(mounted.host.textContent).toContain("Mechanical & elasticity");
    expect(mounted.host.textContent).toContain("7080 kg/m³");
    expect(mounted.host.textContent).toContain("6352 m/s");
    expect(mounted.host.textContent).toContain("Stable (SPD)");
    expect(mocks.lastDialogProps?.targetObjectRole).toBe("solid");

    // Switch symmetry from cubic to trigonal_3m -> reveals C13, C33, C14 and commits canonical trigonal3m StiffnessTensorIR
    const symRow = findElement(
      mounted.host,
      (el) => el.getAttribute("data-row") === "elasticSymmetry",
      "elasticSymmetry row",
    );
    const trigonalItem = findElement(
      symRow,
      (el) => el.getAttribute("data-select-item-value") === "trigonal_3m",
      "trigonal_3m select item",
    );
    act(() => {
      trigonalItem.dispatchEvent(new TestEvent("click", { bubbles: true }));
    });
    expect(
      findElements(mounted.host, (el) => el.getAttribute("data-row") === "c14"),
    ).toHaveLength(1);

    // Apply via Quick Picker Elastic Solids preset (Fused Silica, isotropic)
    const assignBtn = findElement(
      mounted.host,
      (el) => el.tagName === "BUTTON" && Boolean(el.textContent?.includes("Assign from Library")),
      "Assign from Library button",
    );
    act(() => {
      assignBtn.dispatchEvent(new TestEvent("click", { bubbles: true }));
    });
    const sio2Btn = findElement(
      mounted.host,
      (el) => el.getAttribute("data-preset-id") === "preset-sio2",
      "Fused Silica preset button",
    );
    act(() => {
      sio2Btn.dispatchEvent(new TestEvent("click", { bubbles: true }));
    });

    // Isotropic symmetry now reveals Young's modulus E and Poisson's ratio ν
    expect(
      findElements(mounted.host, (el) => el.getAttribute("data-row") === "youngsModulusPa"),
    ).toHaveLength(1);
    expect(
      findElements(mounted.host, (el) => el.getAttribute("data-row") === "poissonsRatio"),
    ).toHaveLength(1);

    const applyBtn = findElement(
      mounted.host,
      (el) => el.tagName === "BUTTON" && Boolean(el.textContent?.includes("Apply")),
    );
    await act(async () => {
      applyBtn?.dispatchEvent(new TestEvent("click", { bubbles: true }));
    });

    expect(mocks.commitTransaction).toHaveBeenCalledTimes(1);
    const [tx] = mocks.commitTransaction.mock.calls[0] as [
      { merge_patch: Record<string, unknown> },
    ];
    expect(tx.merge_patch.elasticity_modules).toEqual([
      expect.objectContaining({
        object_id: "sub-1",
        density_kg_m3: 2200,
        stiffness: expect.objectContaining({
          symmetry: "isotropic",
          lambda_pa: expect.any(Number),
          mu_pa: expect.any(Number),
        }),
      }),
    ]);
    expect(tx.merge_patch.materials).toEqual(
      expect.arrayContaining([
        expect.objectContaining({
          material_class: "elastic_solid",
          name: "Fused Silica (SiO2)",
          properties: expect.objectContaining({
            density_kg_m3: 2200,
            elastic_symmetry: "isotropic",
            youngs_modulus_pa: 73e9,
            poissons_ratio: 0.17,
          }),
        }),
      ]),
    );
    expect(mocks.invalidate).toHaveBeenCalledWith(
      "/v2/sessions/current/model/objects/sub-1/interactions/elasticity",
      23,
    );
    assertNoTemplateInvalidationKeys();
  });

  it("strips stale stiffness/damping keys on symmetry switch, keeps ferromagnet clean on standalone elasticity, and preserves IR rotation/PML/damping", async () => {
    // 1. Unit check for BLOCKER #2: buildCanonicalElasticityModuleIR preserves crystal_rotation_so3,
    //    absorbing_boundary, and kelvin_voigt / rayleigh / combined damping from existingModule.
    const rotation = [
      [0, -1, 0],
      [1, 0, 0],
      [0, 0, 1],
    ];
    const pml = { kind: "ade_cfs_pml", faces: ["x_max"], width_m: 1e-6, target_reflection: 1e-4, f0_hz: 1e9 };
    const voigt = new Array<number>(21).fill(1e-3);
    const baseDraft = {
      density: 7080,
      elasticSymmetry: "cubic" as const,
      youngsModulusPa: 73e9,
      poissonsRatio: 0.17,
      c11: 285.7e9,
      c12: 114.9e9,
      c44: 90.2e9,
      c13: 75e9,
      c33: 245e9,
      c14: 9e9,
      mechanicalDampingEta: 0,
    };

    const preservedKv = buildCanonicalElasticityModuleIR("sub-1", baseDraft, {
      id: "sub-1_el_custom",
      crystal_rotation_so3: rotation,
      absorbing_boundary: pml,
      thermal_bath_enabled: true,
      damping: { kind: "kelvin_voigt", viscosity_voigt_pa_s: voigt },
    });
    expect(preservedKv).toMatchObject({
      id: "sub-1_el_custom",
      crystal_rotation_so3: rotation,
      absorbing_boundary: pml,
      thermal_bath_enabled: true,
      damping: { kind: "kelvin_voigt", viscosity_voigt_pa_s: voigt },
    });

    const upgradedCombined = buildCanonicalElasticityModuleIR(
      "sub-1",
      { ...baseDraft, mechanicalDampingEta: 500 },
      { damping: { kind: "kelvin_voigt", viscosity_voigt_pa_s: voigt } },
    );
    expect(upgradedCombined.damping).toEqual({
      kind: "combined",
      eta_m_per_s: 500,
      viscosity_voigt_pa_s: voigt,
    });

    const preservedRayleigh = buildCanonicalElasticityModuleIR("sub-1", baseDraft, {
      damping: { kind: "rayleigh", alpha_r_per_s: 1e4, beta_r_s: 1e-12 },
    });
    expect(preservedRayleigh.damping).toEqual({
      kind: "rayleigh",
      alpha_r_per_s: 1e4,
      beta_r_s: 1e-12,
    });

    // 2. Unit check for BLOCKER #1(c): standalone elasticityEnabled on a ferromagnet magnet
    //    must NOT write mechanical fields onto SceneMaterialAsset.properties.
    const ferromagnetOnlyProps = resolveMaterialPropertiesFromDraft({
      isElasticSolidBody: false,
      isMagneticBody: true,
      materialClass: "ferromagnet",
      msSet: true,
      ms: 8e5,
      aexSet: true,
      aex: 13e-12,
      alpha: 0.008,
      dindSet: false,
      dind: 0,
      dbulkSet: false,
      dbulk: 0,
      elasticityEnabled: true,
      magnetoelasticEnabled: false,
      density: 8700,
      elasticSymmetry: "cubic",
      c11: 210e9,
      c12: 130e9,
      c44: 80e9,
    });
    expect(ferromagnetOnlyProps).toEqual({
      Ms: 8e5,
      Aex: 13e-12,
      alpha: 0.008,
      Dind: null,
      Dbulk: null,
    });

    // 3. DOM check for BLOCKER #1(a) & IMPORTANT #5 & #6:
    //    Switching an existing trigonal_3m elastic_solid (with mechanical_damping_eta_m_per_s)
    //    to isotropic with eta = 0 strips all stale c11..c14 and damping keys from merge_patch.materials,
    //    shows s⁻¹ damping unit, and filters magnetic presets out of Quick Picker on solid objects.
    mocks.sceneData = {
      revision: 30,
      materials: [
        {
          id: "mat:linbo3",
          material_class: "elastic_solid",
          name: "YZ-LiNbO3",
          properties: {
            Ms: null,
            Aex: null,
            Dind: null,
            Dbulk: null,
            density_kg_m3: 4647,
            elastic_symmetry: "trigonal_3m",
            c11_pa: 203e9,
            c12_pa: 53e9,
            c13_pa: 75e9,
            c14_pa: 9e9,
            c33_pa: 245e9,
            c44_pa: 60e9,
            mechanical_damping_eta_m_per_s: 250,
          },
          references: [],
        },
      ],
      objects: [
        {
          id: "sub-2",
          name: "LiNbO3 Substrate",
          role: "solid",
          material_ref: "mat:linbo3",
          physics_stack: [],
        },
      ],
      elasticity_modules: [
        {
          id: "sub-2_el",
          object_id: "sub-2",
          density_kg_m3: 4647,
          stiffness: {
            symmetry: "trigonal3m",
            c11_pa: 203e9,
            c12_pa: 53e9,
            c13_pa: 75e9,
            c14_pa: 9e9,
            c33_pa: 245e9,
            c44_pa: 60e9,
          },
          damping: { kind: "mass_proportional", eta_m_per_s: 250 },
          crystal_rotation_so3: rotation,
          absorbing_boundary: pml,
          thermal_bath_enabled: false,
        },
      ],
    };
    mocks.materialResourceData = {
      id: "mat:linbo3",
      material_class: "elastic_solid",
      name: "YZ-LiNbO3",
      properties: mocks.sceneData.materials[0]!.properties,
      references: [],
      scene_revision: 30,
    };
    mocks.commitTransaction.mockResolvedValue({
      committed_scene: { ...mocks.sceneData, revision: 31 },
      scene_revision: 31,
    });

    mounted = mountWave4TestElement(
      <ObjectMaterialInspectorPanel selection={makeSelection("sub-2")} />,
    );

    // IMPORTANT #5: mechanical damping uses s⁻¹ (never N·s/m⁴)
    expect(mounted.host.textContent).toContain("s\u207b\u00b9");
    expect(mounted.host.textContent).not.toContain("N\u00b7s/m\u2074");

    // IMPORTANT #6b: Quick Picker on solid hides magnetic presets (no preset-cobalt / preset-permalloy)
    const assignBtn = findElement(
      mounted.host,
      (el) => el.tagName === "BUTTON" && Boolean(el.textContent?.includes("Assign from Library")),
      "Assign from Library button",
    );
    act(() => {
      assignBtn.dispatchEvent(new TestEvent("click", { bubbles: true }));
    });
    expect(
      findElements(mounted.host, (el) => el.getAttribute("data-preset-id") === "preset-cobalt"),
    ).toHaveLength(0);
    expect(
      findElements(mounted.host, (el) => el.getAttribute("data-preset-id") === "preset-ggg"),
    ).toHaveLength(1);
    const closeBtn = findElement(
      mounted.host,
      (el) => el.getAttribute("aria-label") === "Close reference material picker",
      "Close picker button",
    );
    act(() => {
      closeBtn.dispatchEvent(new TestEvent("click", { bubbles: true }));
    });

    // Switch symmetry from trigonal_3m -> isotropic and clear mechanicalDampingEta -> 0
    const symRow = findElement(
      mounted.host,
      (el) => el.getAttribute("data-row") === "elasticSymmetry",
      "elasticSymmetry row",
    );
    const isoItem = findElement(
      symRow,
      (el) => el.getAttribute("data-select-item-value") === "isotropic",
      "isotropic select item",
    );
    act(() => {
      isoItem.dispatchEvent(new TestEvent("click", { bubbles: true }));
    });
    const etaRow = findElement(
      mounted.host,
      (el) => el.getAttribute("data-row") === "mechanicalDampingEta",
      "mechanicalDampingEta row",
    );
    const etaInput = findElement(etaRow, (el) => el.tagName === "INPUT", "eta input");
    act(() => {
      editTextOrNumberInput(etaInput, "0");
    });

    const applyBtn = findElement(
      mounted.host,
      (el) => el.tagName === "BUTTON" && Boolean(el.textContent?.includes("Apply")),
    );
    await act(async () => {
      applyBtn?.dispatchEvent(new TestEvent("click", { bubbles: true }));
    });

    expect(mocks.commitTransaction).toHaveBeenCalledTimes(1);
    const [tx] = mocks.commitTransaction.mock.calls[0] as [
      { merge_patch: { materials: Array<{ properties: Record<string, unknown> }>; elasticity_modules: Array<Record<string, unknown>> } },
    ];
    const updatedMatProps = tx.merge_patch.materials[0]!.properties;
    expect(updatedMatProps).toEqual({
      Ms: null,
      Aex: null,
      Dind: null,
      Dbulk: null,
      density_kg_m3: 4647,
      elastic_symmetry: "isotropic",
      youngs_modulus_pa: 73e9,
      poissons_ratio: 0.17,
      crystal_rotation_so3: rotation,
    });
    expect("c11_pa" in updatedMatProps).toBe(false);
    expect("c14_pa" in updatedMatProps).toBe(false);
    expect("mechanical_damping_eta_m_per_s" in updatedMatProps).toBe(false);
    // Preserved crystal_rotation_so3 & absorbing_boundary in committed elasticity_modules
    expect(tx.merge_patch.elasticity_modules[0]).toMatchObject({
      id: "sub-2_el",
      crystal_rotation_so3: rotation,
      absorbing_boundary: pml,
      damping: { kind: "none" },
    });
  });

  it("enforces isotropic magnetoelastic symmetry validation and hides Elastic Solids in Quick Picker on magnets", async () => {
    mounted = mountWave4TestElement(
      <ObjectMaterialInspectorPanel selection={makeSelection("mag-1")} />,
    );

    // Quick Picker on a magnet must NOT expose Elastic Solids presets
    const assignBtn = findElement(
      mounted.host,
      (el) => el.tagName === "BUTTON" && Boolean(el.textContent?.includes("Assign from Library")),
      "Assign from Library button",
    );
    act(() => {
      assignBtn.dispatchEvent(new TestEvent("click", { bubbles: true }));
    });
    expect(
      findElements(mounted.host, (el) => el.getAttribute("data-preset-id") === "preset-ggg"),
    ).toHaveLength(0);
    expect(
      findElements(mounted.host, (el) => el.getAttribute("data-preset-id") === "preset-cobalt"),
    ).toHaveLength(1);
    const closeBtn = findElement(
      mounted.host,
      (el) => el.getAttribute("aria-label") === "Close reference material picker",
      "Close picker button",
    );
    act(() => {
      closeBtn.dispatchEvent(new TestEvent("click", { bubbles: true }));
    });

    // Enable magnetoelastic coupling (defaults to cubic elasticSymmetry) and select isotropic coupling law
    const melSwitchRow = findElement(
      mounted.host,
      (el) => el.getAttribute("data-row") === "magnetoelasticEnabled",
      "magnetoelasticEnabled row",
    );
    const melSwitch = findElement(
      melSwitchRow,
      (el) => el.getAttribute("role") === "switch",
      "magnetoelastic switch",
    );
    act(() => {
      melSwitch.dispatchEvent(new TestEvent("click", { bubbles: true }));
    });
    const melKindRow = findElement(
      mounted.host,
      (el) => el.getAttribute("data-row") === "magnetoelasticKind",
      "magnetoelasticKind row",
    );
    const isoCouplingItem = findElement(
      melKindRow,
      (el) => el.getAttribute("data-select-item-value") === "isotropic",
      "isotropic coupling item",
    );
    act(() => {
      isoCouplingItem.dispatchEvent(new TestEvent("click", { bubbles: true }));
    });

    // Cross-field validation blocks invalid isotropic coupling on cubic elastic symmetry
    expect(mounted.host.textContent).toContain(
      "Isotropic magnetoelastic coupling requires isotropic elastic symmetry.",
    );
  });

  it("filters session material dropdown options by target object role while preserving activeMaterialId", () => {
    const mixedMaterials = [
      {
        id: "mat:py",
        name: "Permalloy",
        properties: { Ms: 8e5, Aex: 13e-12, alpha: 0.008, Dind: null, Dbulk: null },
      },
      {
        id: "mat:yig",
        material_class: "magnetoelastic" as const,
        name: "YIG",
        properties: {
          Ms: 1.4e5,
          Aex: 3.7e-12,
          alpha: 1e-4,
          Dind: null,
          Dbulk: null,
          density_kg_m3: 5170,
          elastic_symmetry: "cubic" as const,
          c11_pa: 269e9,
          c12_pa: 107.7e9,
          c44_pa: 76.4e9,
          magnetoelastic_kind: "cubic" as const,
          b1_j_m3: 0.348e6,
          b2_j_m3: 0.696e6,
        },
      },
      {
        id: "mat:ggg",
        material_class: "elastic_solid" as const,
        name: "GGG",
        properties: {
          Ms: null,
          Aex: null,
          Dind: null,
          Dbulk: null,
          density_kg_m3: 7080,
          elastic_symmetry: "cubic" as const,
          c11_pa: 285.7e9,
          c12_pa: 114.9e9,
          c44_pa: 90.2e9,
        },
      },
    ];

    expect(
      buildSessionMaterialOptions(mixedMaterials, { targetRole: "solid" }).map((o) => o.id),
    ).toEqual(["mat:ggg"]);
    expect(
      buildSessionMaterialOptions(mixedMaterials, { targetRole: "magnet" }).map((o) => o.id),
    ).toEqual(["mat:py", "mat:yig"]);
    expect(
      buildSessionMaterialOptions(mixedMaterials, { targetRole: "conductor" }).map((o) => o.id),
    ).toEqual(["mat:py"]);
    expect(
      buildSessionMaterialOptions(mixedMaterials, {
        targetRole: "solid",
        activeMaterialId: "mat:py",
      }).map((o) => o.id),
    ).toEqual(["mat:py", "mat:ggg"]);
  });

  it("gates optional uniaxial_anisotropy interaction GET on physics_stack membership to prevent spurious 404s", () => {
    mocks.useObjectInteractionResource.mockClear();
    mounted = mountWave4TestElement(
      <ObjectMaterialInspectorPanel selection={makeSelection("disk-b")} />,
    );
    expect(mocks.useObjectInteractionResource).toHaveBeenCalledWith(
      "disk-b",
      "uniaxial_anisotropy",
      { enabled: false },
    );

    mounted.unmount();
    mounted = null;
    mocks.useObjectInteractionResource.mockClear();

    mounted = mountWave4TestElement(
      <ObjectMaterialInspectorPanel selection={makeSelection("disk-a")} />,
    );
    expect(mocks.useObjectInteractionResource).toHaveBeenCalledWith(
      "disk-a",
      "uniaxial_anisotropy",
      { enabled: true },
    );
  });

  it("authors tetragonal_4mmm, orthorhombic, anisotropic Voigt-21, SO(3) Miller orientation, and Rayleigh/Kelvin-Voigt damping on a solid object", async () => {
    mocks.sceneData = {
      ...mocks.sceneData,
      objects: [
        {
          id: "sub-21",
          name: "Aniso Substrate",
          role: "solid",
          physics_stack: [],
          material_ref: "mat-sub-21",
        },
      ],
      materials: [
        {
          id: "mat-sub-21",
          name: "GGG Substrate",
          material_class: "elastic_solid",
          properties: {
            Ms: null,
            Aex: null,
            Dind: null,
            Dbulk: null,
            density_kg_m3: 7080,
            elastic_symmetry: "cubic",
            c11_pa: 285.7e9,
            c12_pa: 114.9e9,
            c44_pa: 90.2e9,
          },
        },
      ],
      elasticity_modules: [],
      magnetoelastic_modules: [],
    } as SceneResource;

    mounted = mountWave4TestElement(
      <ObjectMaterialInspectorPanel selection={makeSelection("sub-21")} />,
    );

    const symRow = findElement(
      mounted.host,
      (el) => el.getAttribute("data-row") === "elasticSymmetry",
      "elasticSymmetry row",
    );

    // 1. Switch to tetragonal_4mmm and confirm c66 row renders
    const tetItem = findElement(
      symRow,
      (el) => el.getAttribute("data-select-item-value") === "tetragonal_4mmm",
      "tetragonal_4mmm select item",
    );
    act(() => {
      tetItem.dispatchEvent(new TestEvent("click", { bubbles: true }));
    });
    expect(findElements(mounted.host, (el) => el.getAttribute("data-row") === "c66")).toHaveLength(1);

    // 2. Switch to orthorhombic and confirm c22, c23, c55, c66 rows render
    const orthoItem = findElement(
      symRow,
      (el) => el.getAttribute("data-select-item-value") === "orthorhombic",
      "orthorhombic select item",
    );
    act(() => {
      orthoItem.dispatchEvent(new TestEvent("click", { bubbles: true }));
    });
    for (const key of ["c22", "c23", "c55", "c66"]) {
      expect(findElements(mounted.host, (el) => el.getAttribute("data-row") === key)).toHaveLength(1);
    }

    // 3. Switch to anisotropic and verify Voigt-21 matrix editor seeds SPD values
    const anisoItem = findElement(
      symRow,
      (el) => el.getAttribute("data-select-item-value") === "anisotropic",
      "anisotropic select item",
    );
    act(() => {
      anisoItem.dispatchEvent(new TestEvent("click", { bubbles: true }));
    });
    const voigtEditor = findElement(
      mounted.host,
      (el) => el.getAttribute("data-slot") === "voigt21-matrix-editor",
      "Voigt-21 matrix editor",
    );
    expect(voigtEditor.getAttribute("data-valid")).toBe("true");
    expect(voigtEditor.textContent).toContain("Born SPD ✓");

    // 4. Enable CrystalOrientationEditor and build R from Miller [1,-1,0] / [1,1,1]
    const so3Toggle = findElement(
      mounted.host,
      (el) =>
        el.tagName === "INPUT" &&
        el.getAttribute("aria-label") === "Custom crystal orientation (SO(3))",
      "SO(3) toggle",
    );
    act(() => {
      so3Toggle.click();
    });
    const buildMillerBtn = findElement(
      mounted.host,
      (el) => el.tagName === "BUTTON" && el.textContent.trim() === "Build R from Miller",
      "Build R from Miller button",
    );
    act(() => {
      buildMillerBtn.click();
    });
    expect(mounted.host.textContent).toContain("SO(3) valid ✓");

    // 5. Switch damping to kelvin_voigt (verify Akhiezer f·Q preview), then to rayleigh + Q-window helper
    const dampingSelect = findElement(
      mounted.host,
      (el) =>
        el.tagName === "SELECT" &&
        el.getAttribute("aria-label") === "Mechanical damping model",
      "Mechanical damping select",
    );
    act(() => {
      dampingSelect.value = "kelvin_voigt";
      dampingSelect.dispatchEvent(new TestEvent("change", { bubbles: true }));
    });
    const fqPreview = findElement(
      mounted.host,
      (el) => el.getAttribute("data-slot") === "kelvin-voigt-fq-preview",
      "Kelvin-Voigt fQ preview",
    );
    expect(fqPreview.textContent).toContain("η₁₁");
    expect(fqPreview.textContent).toContain("η₄₄");

    act(() => {
      dampingSelect.value = "rayleigh";
      dampingSelect.dispatchEvent(new TestEvent("change", { bubbles: true }));
    });
    const applyQWindowBtn = findElement(
      mounted.host,
      (el) => el.tagName === "BUTTON" && el.textContent.trim() === "Apply α_R, β_R",
      "Apply Q window button",
    );
    act(() => {
      applyQWindowBtn.click();
    });

    // 6. Apply transaction and verify BOTH materials and elasticity_modules emit canonical v2.1 IR
    const applyBtn = findElement(
      mounted.host,
      (el) =>
        el.tagName === "BUTTON" &&
        Boolean(el.textContent?.includes("Apply")) &&
        !el.textContent.includes("α_R"),
      "Apply button",
    );
    await act(async () => {
      applyBtn.dispatchEvent(new TestEvent("click", { bubbles: true }));
    });

    expect(mocks.commitTransaction).toHaveBeenCalledTimes(1);
    const [tx] = mocks.commitTransaction.mock.calls[0] as [
      {
        merge_patch: {
          materials: Array<{ properties: Record<string, unknown> }>;
          elasticity_modules: Array<Record<string, unknown>>;
        };
      },
    ];
    const matProps = tx.merge_patch.materials[0]!.properties;
    expect(matProps.elastic_symmetry).toBe("anisotropic");
    expect(Array.isArray(matProps.voigt_21_pa)).toBe(true);
    expect((matProps.voigt_21_pa as number[]).length).toBe(21);
    expect(Array.isArray(matProps.crystal_rotation_so3)).toBe(true);
    expect(matProps.mechanical_damping).toMatchObject({
      kind: "rayleigh",
      alpha_r_per_s: expect.any(Number),
      beta_r_s: expect.any(Number),
    });
    expect("mechanical_damping_eta_m_per_s" in matProps).toBe(false);

    expect(tx.merge_patch.elasticity_modules[0]).toMatchObject({
      id: "sub-21_elasticity",
      stiffness: {
        symmetry: "anisotropic_voigt21",
        upper_triangle_pa: matProps.voigt_21_pa,
      },
      crystal_rotation_so3: matProps.crystal_rotation_so3,
      damping: matProps.mechanical_damping,
    });
  });

  it("emits exact fullmag-ir symmetry tags and resolved damping payloads in buildCanonicalElasticityModuleIR", () => {
    const baseDraft = {
      density: 4250,
      elasticSymmetry: "tetragonal_4mmm" as const,
      youngsModulusPa: 200e9,
      poissonsRatio: 0.3,
      c11: 268e9,
      c22: 210e9,
      c12: 175e9,
      c13: 147e9,
      c23: 80e9,
      c14: 9e9,
      c33: 484e9,
      c44: 124e9,
      c55: 68e9,
      c66: 190e9,
      voigt21Pa: [
        268e9, 175e9, 147e9, 0, 0, 0,
        268e9, 147e9, 0, 0, 0,
        484e9, 0, 0, 0,
        124e9, 0, 0,
        124e9, 0,
        190e9,
      ],
      crystalRotationSo3: null,
      mechanicalDampingKind: "kelvin_voigt" as const,
      mechanicalDampingEta: 0,
      kelvinVoigtMode: "fq" as const,
      kelvinVoigtFqL: 1e13,
      kelvinVoigtFqT: 1e13,
      kelvinVoigtPaS: new Array<number>(21).fill(0),
      rayleighAlphaR: 0,
      rayleighBetaR: 0,
    };

    const tetIr = buildCanonicalElasticityModuleIR("obj-tet", baseDraft, null);
    expect(tetIr?.stiffness).toEqual({
      symmetry: "tetragonal4mmm",
      c11_pa: 268e9,
      c12_pa: 175e9,
      c13_pa: 147e9,
      c33_pa: 484e9,
      c44_pa: 124e9,
      c66_pa: 190e9,
    });
    expect(tetIr?.damping).toMatchObject({
      kind: "kelvin_voigt",
      viscosity_voigt_pa_s: expect.any(Array),
    });
    expect(
      (tetIr?.damping as { viscosity_voigt_pa_s: number[] }).viscosity_voigt_pa_s,
    ).toHaveLength(21);

    const orthoIr = buildCanonicalElasticityModuleIR(
      "obj-ortho",
      {
        ...baseDraft,
        elasticSymmetry: "orthorhombic",
        c11: 250e9,
        c22: 210e9,
        c33: 230e9,
        c12: 95e9,
        c13: 85e9,
        c23: 80e9,
        c44: 72e9,
        c55: 68e9,
        c66: 75e9,
        mechanicalDampingKind: "combined",
        mechanicalDampingEta: 350,
        kelvinVoigtPaS: (tetIr?.damping as { viscosity_voigt_pa_s: number[] })
          .viscosity_voigt_pa_s,
      },
      null,
    );
    expect(orthoIr?.stiffness).toEqual({
      symmetry: "orthorhombic",
      c11_pa: 250e9,
      c22_pa: 210e9,
      c33_pa: 230e9,
      c12_pa: 95e9,
      c13_pa: 85e9,
      c23_pa: 80e9,
      c44_pa: 72e9,
      c55_pa: 68e9,
      c66_pa: 75e9,
    });
    expect(orthoIr?.damping).toEqual({
      kind: "combined",
      eta_m_per_s: 350,
      viscosity_voigt_pa_s: (tetIr?.damping as { viscosity_voigt_pa_s: number[] })
        .viscosity_voigt_pa_s,
    });
  });

  it("hydrates and commits v2.1 Barnett/EdH, Nanson shape rotation, normalized shape_normal, and Taylor-Hood P2/P1 header fact", () => {
    const scene = {
      revision: 9,
      objects: [
        { id: "yig-v21", name: "YIG Film", role: "magnet", material_ref: "mat-yig", physics_stack: [] },
        { id: "pdms-sub", name: "PDMS Elastomer", role: "solid", material_ref: "mat-pdms", physics_stack: [] },
      ],
      materials: [
        { id: "mat-yig", name: "YIG", material_class: "magnetoelastic", properties: { Ms: 140e3, Aex: 3.7e-12, alpha: 0.001 } },
        {
          id: "mat-pdms",
          name: "PDMS",
          material_class: "elastic_solid",
          properties: {
            density_kg_m3: 970,
            elastic_symmetry: "isotropic",
            youngs_modulus_pa: 3e6,
            poissons_ratio: 0.4995,
          },
        },
      ],
      magnetoelastic_modules: [
        {
          id: "yig-v21_magnetoelastic",
          object_id: "yig-v21",
          law: { kind: "cubic", name: "yig_mel", b1: 3.48e5, b2: 6.96e5 },
          include_lattice_rotation: true,
          include_barnett_gyromagnetic: true,
          include_shape_rotation: true,
          anisotropy_reference: "stress_free",
          shape_normal: [0, 0.6, 0.8],
        },
      ],
    } as never;

    const melDraft = buildBaselineMaterialDraft("yig-v21", "YIG Film", scene);
    expect(melDraft.includeBarnettGyromagnetic).toBe(true);
    expect(melDraft.includeShapeRotation).toBe(true);
    expect(melDraft.shapeNormal).toEqual([0, 0.6, 0.8]);

    const rebuilt = buildCanonicalMagnetoelasticModuleIR(
      "yig-v21",
      {
        ...melDraft,
        includeBarnettGyromagnetic: false,
        includeShapeRotation: true,
        shapeNormal: [0, 3, 4],
      },
      null,
    );
    expect(rebuilt.include_barnett_gyromagnetic).toBe(false);
    expect(rebuilt.include_shape_rotation).toBe(true);
    expect(rebuilt.shape_normal).toEqual([0, 0.6, 0.8]);

    // Near-incompressible elastomer surfaces automatic Taylor-Hood P2/P1 fact in header
    const pdmsDraft = buildBaselineMaterialDraft("pdms-sub", "PDMS Elastomer", scene);
    const pdmsFacts = buildMaterialHeaderFacts(pdmsDraft);
    expect(pdmsFacts.some((f) => f.id === "taylor-hood" && String(f.value).includes("Taylor-Hood P2/P1"))).toBe(
      true,
    );
  });
}, 25_000);
