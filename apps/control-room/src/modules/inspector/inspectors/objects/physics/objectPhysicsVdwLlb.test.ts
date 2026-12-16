import { describe, expect, it } from "vitest";

import type { JsonObject, ObjectInteractionResource, SceneResource } from "@/kernel/api/apiTypes";
import { computeSceneGeometryBoundsMeters } from "@/shared/domain/geometry/sceneGeometryBounds";

import {
  buildBaselineFromScene as buildGeometryBaselineFromScene,
  serializeGeometryPayload,
  validateWrinkleShell,
} from "../geometry";
import {
  buildBaselineMaterialDraft,
  resolveMaterialPropertiesFromDraft,
} from "../material/materialShared";
import { buildExchangeObjectParams } from "./ExchangeAndDmiSpecs";
import {
  evaluatePhysicsModuleConflictOrLaneError,
  hydratePhysicsModuleBaseline,
} from "./physicsModuleHydration";
import { applyThermalOrPbcStudyPatch } from "./ThermalAndTransportPhysicsSpecs";

function baseSceneFixture(): SceneResource {
  return {
    version: "scene.v2",
    revision: 5,
    materials: [
      {
        id: "mat_cgt",
        name: "Cr2Ge2Te6",
        properties: {
          Ms: 160e3,
          Aex: 2.0e-12,
          A_perp: 0.1e-12,
          Tc: 61.0,
          alpha: 0.02,
        } as never,
      },
    ],
    objects: [
      {
        id: "cgt_wrinkle",
        name: "CGT Wrinkle",
        role: "magnet",
        material_ref: "mat_cgt",
        geometry: {
          geometry_kind: "WrinkleShell",
          geometry_params: {
            width: 800e-9,
            period_y: 200e-9,
            thickness: 12e-9,
            profile_expr: "45e-9 * exp(-(x / 120e-9)**2)",
            membrane_strain: 0.005,
            c13_over_c33: 0.25,
            z0: 0,
          },
        },
        transform: {
          translation: [0, 0, 0],
          rotation_quat: [0, 0, 0, 1],
          scale: [1, 1, 1],
          pivot: [0, 0, 0],
        },
        physics_stack: [
          {
            kind: "exchange",
            enabled: true,
            params: {
              a_perp: 0.1e-12,
            },
          },
        ],
        material_parameter_fields: [
          {
            assignment_id: "cgt_wrinkle:object:tc",
            parameter: "tc" as never,
            priority: 0,
            conflict_policy: "higher_priority_wins",
            value: {
              kind: "function",
              frame: "object",
              unit: "K",
              function: {
                expression_version: "field_expr.v1",
                outputs: ["61.0 + 65.0 * exp(-(x / 120e-9)**2)"],
              },
            } as never,
          },
        ],
      } as never,
    ],
    study: {
      exchange_enabled: true,
      demag_enabled: true,
      thermodynamics: {
        allow_zero_ms: true,
        scaling: {
          tc0_k: 61.0,
          nu_a: 1.8,
          nu_k: 3.0,
          nu_d: 1.8,
          kuzmin_s: 1.6,
          kuzmin_beta: 0.36,
          temperature_k: 70.0,
          allow_zero_ms: true,
          chi_pm_curie_constant_k: 0.0,
        },
      },
      dynamics: {
        kind: "llb",
        temperature_k: 70.0,
        spin_s: 1.5,
        lambda_damp: 0.02,
        stochastic: true,
        thermal_seed: "42",
        m_reg: 1e-12,
      },
    },
  };
}

describe("vdW A_perp, Spatial Tc_field & StrainThermodynamicLaw, LLB vs LLG, and WrinkleShell Inspector", () => {
  it("hydrates and serializes vdW anisotropic interlayer exchange A_perp (scalar and spatial field)", () => {
    const scene = baseSceneFixture();
    const obj = scene.objects![0]!;
    const mat = scene.materials![0]!;

    const exchangeDraft = hydratePhysicsModuleBaseline({
      matId: mat.id,
      matProperties: mat.properties,
      moduleKind: "exchange",
      objectId: obj.id,
      objectInteractionData: {
        enabled: true,
        interaction_kind: "exchange",
        object_id: obj.id,
        params: { a_perp: 0.1e-12 },
        present: true,
        scene_revision: 5,
        session_id: "sess-cgt",
        storage: "object_interaction",
      } as ObjectInteractionResource,
      objectInteractionStatus: "ready",
      physicsActivation: "active",
      physicsGraphModuleCount: 1,
      physicsGraphStatus: "ready",
      physicsModuleId: "exchange",
      rawKind: "exchange",
      scene,
      sceneObj: obj as never,
      sceneStudy: scene.study,
      scopeKind: "object",
      selectedGraphModule: null,
    });

    expect(exchangeDraft.vdwAnisotropicExchange).toBe(true);
    expect(exchangeDraft.aPerpMode).toBe("uniform");
    expect(exchangeDraft.aPerp).toBeCloseTo(0.1e-12);
    expect(buildExchangeObjectParams(exchangeDraft)).toEqual({
      a_perp: 0.1e-12,
      a_perp_field: null,
    });

    // Switch to spatial field expression
    const spatialDraft = {
      ...exchangeDraft,
      aPerpMode: "function" as const,
      aPerpExpr: "0.1e-12 * (1 + 0.5 * exp(-(x / 120e-9)**2))",
      aPerpFrame: "object" as const,
    };
    const spatialParams = buildExchangeObjectParams(spatialDraft);
    expect(spatialParams.a_perp).toBeNull();
    expect(spatialParams.a_perp_field).toMatchObject({
      kind: "function",
      frame: "object",
      unit: "J/m",
      function: {
        expression_version: "field_expr.v1",
        outputs: ["0.1e-12 * (1 + 0.5 * exp(-(x / 120e-9)**2))"],
      },
    });

    // Disabling vdW anisotropy resets to isotropic (a_perp = null)
    const isotropicParams = buildExchangeObjectParams({
      ...exchangeDraft,
      vdwAnisotropicExchange: false,
    });
    expect(isotropicParams).toEqual({ a_perp: null, a_perp_field: null });

    // Negative A_perp fails validation
    const err = evaluatePhysicsModuleConflictOrLaneError(
      { ...exchangeDraft, aPerp: -1e-13 },
      "fem",
      null,
      scene.objects,
      scene.study,
      scene.materials,
    );
    expect(err).toMatch(/non-negative/i);
  });

  it("hydrates, validates, and serializes Spatial Tc_field & StrainThermodynamicLaw toggle", () => {
    const scene = baseSceneFixture();
    const obj = scene.objects![0]!;
    const mat = scene.materials![0]!;

    const thermoDraft = hydratePhysicsModuleBaseline({
      matId: mat.id,
      matProperties: mat.properties,
      moduleKind: "thermodynamics",
      objectId: obj.id,
      objectInteractionData: null,
      objectInteractionStatus: "idle",
      physicsActivation: "active",
      physicsGraphModuleCount: 1,
      physicsGraphStatus: "ready",
      physicsModuleId: "thermodynamics",
      rawKind: "thermodynamics",
      scene,
      sceneObj: obj as never,
      sceneStudy: scene.study,
      scopeKind: "object",
      selectedGraphModule: null,
    });

    expect(thermoDraft.tcMode).toBe("function");
    expect(thermoDraft.tcExpr).toBe("61.0 + 65.0 * exp(-(x / 120e-9)**2)");
    expect(thermoDraft.strainLawEnabled).toBe(true);
    expect(thermoDraft.strainTc0K).toBe(61.0);
    expect(thermoDraft.strainTemperatureSet).toBe(true);
    expect(thermoDraft.strainTemperatureK).toBe(70.0);
    expect(thermoDraft.strainAllowZeroMs).toBe(true);

    const studyPatch: JsonObject = {};
    expect(applyThermalOrPbcStudyPatch(thermoDraft, studyPatch)).toBe(true);
    expect(studyPatch.thermodynamics).toEqual({
      allow_zero_ms: true,
      scaling: {
        tc0_k: 61.0,
        nu_a: 1.8,
        nu_k: 3.0,
        nu_d: 1.8,
        kuzmin_s: 1.6,
        kuzmin_beta: 0.36,
        temperature_k: 70.0,
        allow_zero_ms: true,
        chi_pm_curie_constant_k: 0.0,
      },
    });

    // Toggling off clears study.thermodynamics cleanly
    const offPatch: JsonObject = {};
    applyThermalOrPbcStudyPatch({ ...thermoDraft, strainLawEnabled: false }, offPatch);
    expect(offPatch.thermodynamics).toBeNull();

    // Invalid beta >= 1 fails validation
    const betaErr = evaluatePhysicsModuleConflictOrLaneError(
      { ...thermoDraft, strainKuzminBeta: 1.2 },
      "fem",
      null,
      scene.objects,
      scene.study,
      scene.materials,
    );
    expect(betaErr).toMatch(/kuzmin_beta/i);
  });

  it("cleanly separates LLB dynamics parameters from LLG and validates fail-closed bounds", () => {
    const scene = baseSceneFixture();
    const llbDraft = hydratePhysicsModuleBaseline({
      matId: undefined,
      matProperties: undefined,
      moduleKind: "llb_dynamics",
      objectId: null,
      objectInteractionData: null,
      objectInteractionStatus: "idle",
      physicsActivation: "active",
      physicsGraphModuleCount: 1,
      physicsGraphStatus: "ready",
      physicsModuleId: "llb_dynamics",
      rawKind: "llb_dynamics",
      scene,
      sceneObj: undefined,
      sceneStudy: scene.study,
      scopeKind: "global",
      selectedGraphModule: null,
    });

    expect(llbDraft.dynamicsKind).toBe("llb");
    expect(llbDraft.llbTemperatureK).toBe(70.0);
    expect(llbDraft.llbSpinS).toBe(1.5);
    expect(llbDraft.llbLambdaDamp).toBe(0.02);
    expect(llbDraft.llbStochastic).toBe(true);
    expect(llbDraft.llbThermalSeed).toBe("42");
    expect(llbDraft.llbMReg).toBe(1e-12);

    const llbPatch: JsonObject = {};
    expect(applyThermalOrPbcStudyPatch(llbDraft, llbPatch)).toBe(true);
    expect(llbPatch.dynamics).toEqual({
      kind: "llb",
      temperature_k: 70.0,
      spin_s: 1.5,
      lambda_damp: 0.02,
      stochastic: true,
      thermal_seed: "42",
      m_reg: 1e-12,
    });

    // Switching back to LLG emits clean LLG kind with zero LLB fields
    const llgPatch: JsonObject = {};
    applyThermalOrPbcStudyPatch({ ...llbDraft, dynamicsKind: "llg" }, llgPatch);
    expect(llgPatch.dynamics).toEqual({ kind: "llg" });

    // Invalid LLB temperature_k <= 0 rejected fail-closed
    const tempErr = evaluatePhysicsModuleConflictOrLaneError(
      { ...llbDraft, llbTemperatureK: 0 },
      "fdm",
      null,
      scene.objects,
      scene.study,
      scene.materials,
    );
    expect(tempErr).toMatch(/temperature_k/i);

    // Invalid LLB seed rejected fail-closed
    const seedErr = evaluatePhysicsModuleConflictOrLaneError(
      { ...llbDraft, llbThermalSeed: "007" },
      "fdm",
      null,
      scene.objects,
      scene.study,
      scene.materials,
    );
    expect(seedErr).toMatch(/thermal_seed/i);
  });

  it("round-trips A_perp and Tc through Material Inspector draft and properties", () => {
    const scene = baseSceneFixture();
    const matDraft = buildBaselineMaterialDraft("cgt_wrinkle", "CGT Wrinkle", scene);
    expect(matDraft.aPerpSet).toBe(true);
    expect(matDraft.aPerp).toBeCloseTo(0.1e-12);
    expect(matDraft.tcSet).toBe(true);
    expect(matDraft.tc).toBe(61.0);

    const resolved = resolveMaterialPropertiesFromDraft(matDraft) as Record<string, unknown>;
    expect(resolved.A_perp).toBeCloseTo(0.1e-12);
    expect(resolved.Tc).toBe(61.0);

    const cleared = resolveMaterialPropertiesFromDraft({
      ...matDraft,
      aPerpSet: false,
      tcSet: false,
    }) as Record<string, unknown>;
    expect(cleared.A_perp).toBeNull();
    expect(cleared.Tc).toBeNull();
  });

  it("hydrates, validates, bounds, and serializes WrinkleShell geometry parameters", () => {
    const scene = baseSceneFixture();
    const geomDraft = buildGeometryBaselineFromScene(
      {
        kind: "object.geometry",
        label: "CGT Wrinkle",
        nodeId: "model:object:cgt_wrinkle:geometry",
        objectId: "cgt_wrinkle",
        ref: { kind: "object.geometry", objectId: "cgt_wrinkle", type: "scene-object" },
      },
      scene,
      false,
    );

    expect(geomDraft.primitiveKind).toBe("WrinkleShell");
    expect(geomDraft.width).toBeCloseTo(800e-9);
    expect(geomDraft.wrinklePeriodY).toBeCloseTo(200e-9);
    expect(geomDraft.wrinkleThickness).toBeCloseTo(12e-9);
    expect(geomDraft.wrinkleProfileExpr).toBe("45e-9 * exp(-(x / 120e-9)**2)");
    expect(geomDraft.wrinkleMembraneStrain).toBeCloseTo(0.005);
    expect(geomDraft.wrinkleC13OverC33).toBeCloseTo(0.25);

    const payload = serializeGeometryPayload(geomDraft);
    expect(payload).toMatchObject({
      geometry_kind: "WrinkleShell",
      geometry_params: {
        width: 800e-9,
        period_y: 200e-9,
        thickness: 12e-9,
        profile_expr: "45e-9 * exp(-(x / 120e-9)**2)",
        membrane_strain: 0.005,
        c13_over_c33: 0.25,
        z0: 0,
      },
    });

    const bounds = computeSceneGeometryBoundsMeters(payload);
    expect(bounds).not.toBeNull();
    expect(bounds!.size[0]).toBeCloseTo(800e-9);
    expect(bounds!.size[1]).toBeCloseTo(200e-9);
    expect(bounds!.size[2]).toBeCloseTo(12e-9);

    const invalid = validateWrinkleShell({
      width: 0,
      wrinklePeriodY: -10e-9,
      wrinkleThickness: 0,
      wrinkleProfileExpr: "   ",
      wrinkleMembraneStrain: Number.NaN,
      wrinkleC13OverC33: Number.POSITIVE_INFINITY,
      z0: 0,
    });
    expect(invalid.valid).toBe(false);
    expect(invalid.errors.width).toBeDefined();
    expect(invalid.errors.wrinklePeriodY).toBeDefined();
    expect(invalid.errors.wrinkleThickness).toBeDefined();
    expect(invalid.errors.wrinkleProfileExpr).toBeDefined();
  });
});
