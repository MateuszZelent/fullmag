import { describe, expect, it } from "vitest";

import type { SceneResource } from "@/kernel/api/apiTypes";

import {
  CURVILINEAR_FIELD_EXPRESSION_VERSION,
  curvilinearVectorDraftEquals,
  formatCurvilinearVectorSummary,
  parseCurvilinearVectorField,
  serializeCurvilinearMaterialParameterField,
  serializeCurvilinearVectorFieldToSceneField,
  validateCurvilinearVectorField,
} from "./curvilinearNormalField";
import {
  buildAtomicMaterialCommitMergePatch,
  computeAnisotropySyncPlan,
} from "./material/materialCanonicalPatch";
import {
  buildBaselineMaterialDraft,
  buildUniaxialInteractionPayload,
} from "./material/materialShared";
import { buildAnisotropyObjectParams } from "./physics/AnisotropyAndZeemanSpecs";
import { buildExchangeOrDmiObjectParams } from "./physics/ExchangeAndDmiSpecs";
import { hydratePhysicsModuleBaseline } from "./physics/physicsModuleHydration";

describe("curvilinearNormalField", () => {
  it("hydrates and serializes surface_normal with polarity and source", () => {
    const parsed = parseCurvilinearVectorField(
      {
        kind: "surface_normal",
        polarity: "inward",
        source: "analytic_sdf",
      },
      undefined,
      [0, 0, 1],
    );
    expect(parsed.mode).toBe("surface_normal");
    expect(parsed.polarity).toBe("inward");
    expect(parsed.source).toBe("analytic_sdf");
    expect(validateCurvilinearVectorField(parsed, "Interface normal")).toBeNull();
    expect(formatCurvilinearVectorSummary(parsed)).toBe(
      "Surface normal (inward · analytic SDF)",
    );

    const serialized = serializeCurvilinearVectorFieldToSceneField(parsed);
    expect(serialized).toEqual({
      kind: "surface_normal",
      polarity: "inward",
      source: "analytic_sdf",
    });
  });

  it("round-trips vector_function preserving Python metadata and enforcing non-empty expressions", () => {
    const parsed = parseCurvilinearVectorField(
      {
        kind: "vector_function",
        frame: "world",
        function: {
          expression_version: CURVILINEAR_FIELD_EXPRESSION_VERSION,
          name: "radial_shell_normal",
          parameters: [{ name: "r0", value: 1e-8 }],
          locals: [{ name: "r", expression: "sqrt(x*x + y*y + z*z)" }],
          outputs: ["x / r", "y / r", "z / r"],
        },
      },
      [0, 0, 1],
    );
    expect(parsed.mode).toBe("vector_function");
    expect(parsed.frame).toBe("world");
    expect(parsed.exprX).toBe("x / r");
    expect(parsed.exprY).toBe("y / r");
    expect(parsed.exprZ).toBe("z / r");
    expect(validateCurvilinearVectorField(parsed, "Axis")).toBeNull();

    const serialized = serializeCurvilinearVectorFieldToSceneField(parsed);
    expect(serialized).toEqual({
      kind: "vector_function",
      frame: "world",
      function: {
        expression_version: "field_expr.v1",
        name: "radial_shell_normal",
        parameters: [{ name: "r0", value: 1e-8 }],
        locals: [{ name: "r", expression: "sqrt(x*x + y*y + z*z)" }],
        outputs: ["x / r", "y / r", "z / r"],
      },
    });

    const invalid = { ...parsed, exprY: "   " };
    expect(validateCurvilinearVectorField(invalid, "Axis")).toContain(
      "requires non-empty x, y, and z",
    );
  });

  it("preserves sampled vector fields verbatim and supports constant material parameter serialization", () => {
    const sampled = {
      kind: "sampled",
      asset_id: "normal_field_01",
      component_count: 3,
      location: "node",
      unit: "1",
    };
    const parsedSampled = parseCurvilinearVectorField(sampled, [0, 0, 1]);
    expect(parsedSampled.mode).toBe("sampled");
    expect(serializeCurvilinearMaterialParameterField(parsedSampled)).toEqual(
      sampled,
    );

    const uniform = parseCurvilinearVectorField(null, [0, 3, 4]);
    expect(uniform.mode).toBe("uniform");
    expect(serializeCurvilinearVectorFieldToSceneField(uniform)).toBeNull();
    expect(serializeCurvilinearMaterialParameterField(uniform)).toEqual({
      kind: "constant",
      unit: null,
      value: [0, 0.6, 0.8],
    });
    expect(
      curvilinearVectorDraftEquals(uniform, {
        ...uniform,
        uniform: [1, 0, 0],
      }),
    ).toBe(false);
  });

  it("serializes mutually exclusive interface_normal vs interface_normal_field in physics module", () => {
    const baseScene = {
      revision: 3,
      materials: [{ id: "mat:co", name: "Co", properties: { Ms: 1.4e6, Aex: 1.5e-11, Dind: 3e-3 } }],
      objects: [
        {
          id: "shell",
          name: "Shell",
          role: "magnet",
          material_ref: "mat:co",
          physics_stack: [
            {
              kind: "interfacial_dmi",
              enabled: true,
              params: {
                dind: 3e-3,
                interface_normal_field: {
                  kind: "surface_normal",
                  polarity: "outward",
                  source: "auto",
                },
              },
            },
          ],
        },
      ],
    } as unknown as SceneResource;

    const draft = hydratePhysicsModuleBaseline({
      matId: "mat:co",
      matProperties: baseScene.materials?.[0]?.properties,
      moduleKind: "interfacial_dmi",
      objectId: "shell",
      objectInteractionData: null,
      objectInteractionStatus: "idle",
      physicsActivation: "active",
      physicsGraphModuleCount: 0,
      physicsGraphStatus: "idle",
      physicsModuleId: "interfacial_dmi",
      rawKind: "interfacial_dmi",
      scene: baseScene,
      sceneObj: baseScene.objects?.[0] as never,
      sceneStudy: {},
      scopeKind: "object",
      selectedGraphModule: null,
    });

    expect(draft.interfaceNormalMode).toBe("surface_normal");
    expect(draft.interfaceNormalPolarity).toBe("outward");
    expect(draft.interfaceNormalSource).toBe("auto");

    const surfacePayload = buildExchangeOrDmiObjectParams(draft);
    expect(surfacePayload).toEqual({
      dind: 3e-3,
      interface_normal_field: {
        kind: "surface_normal",
        polarity: "outward",
        source: "auto",
      },
    });
    expect(surfacePayload).not.toHaveProperty("interface_normal");

    const uniformPayload = buildExchangeOrDmiObjectParams({
      ...draft,
      interfaceNormalMode: "uniform",
      interfaceNormal: [0, 0, 2],
    });
    expect(uniformPayload).toEqual({
      dind: 3e-3,
      interface_normal: [0, 0, 1],
      interface_normal_field: null,
    });
  });

  it("serializes uniaxial axis_field in both Physics Module and Object Material without clobbering interface_normal_field", () => {
    const scene = {
      revision: 5,
      materials: [
        {
          id: "mat:co",
          name: "Co",
          properties: { Ms: 1.4e6, Aex: 1.5e-11, alpha: 0.01, Dind: 3e-3 },
        },
      ],
      objects: [
        {
          id: "shell",
          name: "Shell",
          role: "magnet",
          material_ref: "mat:co",
          physics_stack: [
            {
              kind: "uniaxial_anisotropy",
              enabled: true,
              params: {
                ku1: 8e5,
                ku2: 0,
                axis: [0, 0, 1],
              },
            },
            {
              kind: "interfacial_dmi",
              enabled: false,
              params: {
                dind: 3e-3,
                interface_normal_field: {
                  kind: "surface_normal",
                  polarity: "inward",
                  source: "mesh_harmonic",
                },
              },
            },
          ],
        },
      ],
    } as unknown as SceneResource;

    const prev = buildBaselineMaterialDraft("shell", "Shell", scene);
    expect(prev.uniaxialAxisMode).toBe("uniform");

    const next = {
      ...prev,
      uniaxialAxisMode: "surface_normal" as const,
      uniaxialAxisPolarity: "outward" as const,
      uniaxialAxisSource: "analytic_sdf" as const,
      activateRequiredPhysics: true,
    };
    const sync = computeAnisotropySyncPlan(
      next,
      prev,
      new Map([
        ["uniaxial_anisotropy", true],
        ["interfacial_dmi", false],
      ]),
    );
    expect(sync.uniaxialChanged).toBe(true);

    const uniaxialPayload = buildUniaxialInteractionPayload(next);
    expect(uniaxialPayload.params).toEqual({
      ku1: 8e5,
      ku2: 0,
      axis: [0, 0, 1],
      axis_field: {
        kind: "surface_normal",
        polarity: "outward",
        source: "analytic_sdf",
      },
    });

    const patchResult = buildAtomicMaterialCommitMergePatch({
      sceneData: scene,
      objectId: "shell",
      draft: next,
      prev,
      resolvedMatId: "mat:co",
      resolvedMaterialClass: "ferromagnet",
      propertiesPayload: scene.materials![0]!.properties,
      prevProperties: scene.materials![0]!.properties,
      isExplicitUnassign: false,
      shouldCreateNewMaterial: false,
      materialReassigned: false,
      constantsChanged: false,
      needsConstitutivePatch: false,
      needsElasticityModuleSync: false,
      effectiveElasticityActive: false,
      needsMagnetoelasticModuleSync: false,
      effectiveMagnetoelasticActive: false,
      effectiveUniaxialDraft: sync.effectiveUniaxialDraft,
      uniaxialChanged: sync.uniaxialChanged,
      effectiveCubicEnabled: sync.effectiveCubicEnabled,
      cubicChanged: sync.cubicChanged,
      optInObjectInteractions: ["interfacial_dmi"],
      enableDemag: false,
      enableExchange: false,
    });

    const patchedObjects = patchResult.mergePatch.objects as Array<{
      id: string;
      physics_stack?: Array<{ kind: string; params?: Record<string, unknown> }>;
    }>;
    const patchedShell = patchedObjects.find((o) => o.id === "shell");
    const patchedUni = patchedShell?.physics_stack?.find(
      (e) => e.kind === "uniaxial_anisotropy",
    );
    expect(patchedUni?.params?.axis_field).toEqual({
      kind: "surface_normal",
      polarity: "outward",
      source: "analytic_sdf",
    });

    const patchedDmi = patchedShell?.physics_stack?.find(
      (e) => e.kind === "interfacial_dmi",
    );
    expect(patchedDmi?.params?.interface_normal_field).toEqual({
      kind: "surface_normal",
      polarity: "inward",
      source: "mesh_harmonic",
    });
    expect(patchedDmi?.params).not.toHaveProperty("interface_normal");

    // Physics module uniaxial serializer also clears axis_field to null when uniform
    const physUniDraft = hydratePhysicsModuleBaseline({
      matId: "mat:co",
      matProperties: scene.materials?.[0]?.properties,
      moduleKind: "uniaxial_anisotropy",
      objectId: "shell",
      objectInteractionData: null,
      objectInteractionStatus: "idle",
      physicsActivation: "active",
      physicsGraphModuleCount: 0,
      physicsGraphStatus: "idle",
      physicsModuleId: "uniaxial_anisotropy",
      rawKind: "uniaxial_anisotropy",
      scene,
      sceneObj: scene.objects?.[0] as never,
      sceneStudy: {},
      scopeKind: "object",
      selectedGraphModule: null,
    });
    expect(buildAnisotropyObjectParams(physUniDraft)).toEqual({
      ku1: 8e5,
      ku2: 0,
      axis: [0, 0, 1],
      axis_field: null,
    });
  });
});
