import { describe, expect, it } from "vitest";

import { resolveMaterialPropertiesFromDraft } from "./materialMechanicsHelpers";
import { buildCanonicalMagnetoelasticModuleIR } from "./materialMechanicsIrBuilders";
import type { UnifiedObjectMaterialDraft } from "./materialDraftTypes";

function lambdaDraft(): UnifiedObjectMaterialDraft {
  const draft = {
    isElasticSolidBody: false,
    isMagneticBody: true,
    materialClass: "magnetoelastic",
    magnetoelasticEnabled: true,
    magnetoelasticKind: "cubic",
    magnetoelasticB1Input: "lambda100",
    magnetoelasticB2Input: "lambda111",
    lambdaS: 20e-6,
    lambda100: 2e-6,
    lambda111: -1e-6,
    b1: -12.5e6,
    b2: -4.3e6,
    b3: 0,
    b4: 0,
    anisotropyReference: "stress_free",
    includeLatticeRotation: true,
    includeBarnettGyromagnetic: false,
    includeShapeRotation: false,
    shapeNormal: [0, 0, 1],
    elasticityEnabled: true,
    density: 5170,
    elasticSymmetry: "cubic",
    youngsModulusPa: 200e9,
    poissonsRatio: 0.3,
    c11: 269e9,
    c12: 107.7e9,
    c44: 76.4e9,
    c13: 107.7e9,
    c33: 269e9,
    c14: 0,
    c22: 269e9,
    c23: 107.7e9,
    c55: 76.4e9,
    c66: 76.4e9,
    voigt21Pa: Array(21).fill(0),
    crystalRotationSo3: null,
    mechanicalDampingKind: "none",
    mechanicalDampingEta: 0,
    kelvinVoigtMode: "fq",
    kelvinVoigtFqL: 0,
    kelvinVoigtFqT: 0,
    kelvinVoigtPaS: Array(21).fill(0),
    rayleighAlphaR: 0,
    rayleighBetaR: 0,
    msSet: true,
    ms: 140e3,
    aexSet: true,
    aex: 3.7e-12,
    alpha: 0.001,
    dindSet: false,
    dind: 0,
    dbulkSet: false,
    dbulk: 0,
  };
  return draft as unknown as UnifiedObjectMaterialDraft;
}

describe("material magnetostriction parameterization", () => {
  it("preserves lambda catalog inputs and resolves canonical B values by the Python equations", () => {
    const draft = lambdaDraft();
    const properties = resolveMaterialPropertiesFromDraft(draft);
    expect(properties.lambda_100).toBe(2e-6);
    expect(properties.lambda_111).toBe(-1e-6);
    expect(properties.b1_j_m3).toBeUndefined();
    expect(properties.b2_j_m3).toBeUndefined();

    const ir = buildCanonicalMagnetoelasticModuleIR("yig", draft);
    expect(ir.law).toMatchObject({
      kind: "cubic",
      b1: -483900,
      b2: 229200,
    });
  });
});
