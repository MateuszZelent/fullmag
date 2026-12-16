import { describe, expect, it } from "vitest";

import {
  CURVILINEAR_FIELD_EXPRESSION_VERSION,
} from "./curvilinearNormalField";
import {
  curvilinearScalarDraftEquals,
  findObjectMaterialParameterField,
  parseCurvilinearScalarField,
  serializeCurvilinearScalarFieldToSceneField,
  upsertObjectMaterialParameterField,
  validateCurvilinearScalarField,
} from "./curvilinearScalarField";

describe("curvilinearScalarField", () => {
  it("parses and round-trips uniform, function, and sampled scalar fields", () => {
    const uniform = parseCurvilinearScalarField(null, 0.12e-12, 0.1e-12, "0.1e-12", "J/m");
    expect(uniform.mode).toBe("uniform");
    expect(uniform.uniform).toBe(0.12e-12);
    expect(serializeCurvilinearScalarFieldToSceneField(uniform)).toBeNull();

    const rawFn = {
      kind: "function",
      frame: "world",
      unit: "K",
      function: {
        expression_version: CURVILINEAR_FIELD_EXPRESSION_VERSION,
        name: "cgt_wrinkle_tc",
        outputs: ["61.0 + 45.0 * exp(-(x / 120e-9)**2)"],
        parameters: [{ name: "Tc0", value: 61.0 }],
      },
    };
    const parsedFn = parseCurvilinearScalarField(rawFn, 61.0, 61.0, "61.0", "K");
    expect(parsedFn.mode).toBe("function");
    expect(parsedFn.frame).toBe("world");
    expect(parsedFn.expr).toBe("61.0 + 45.0 * exp(-(x / 120e-9)**2)");

    const serialized = serializeCurvilinearScalarFieldToSceneField(parsedFn);
    expect(serialized).toEqual({
      kind: "function",
      frame: "world",
      unit: "K",
      function: {
        expression_version: CURVILINEAR_FIELD_EXPRESSION_VERSION,
        name: "cgt_wrinkle_tc",
        outputs: ["61.0 + 45.0 * exp(-(x / 120e-9)**2)"],
        parameters: [{ name: "Tc0", value: 61.0 }],
      },
    });
    expect(curvilinearScalarDraftEquals(parsedFn, parseCurvilinearScalarField(serialized, 61.0, 61.0, "61.0", "K"))).toBe(true);

    const rawSampled = {
      kind: "sampled",
      asset_id: "tc_mesh_field",
      location: "nodal",
      unit: "K",
    };
    const parsedSampled = parseCurvilinearScalarField(rawSampled, 61.0, 61.0, "61.0", "K");
    expect(parsedSampled.mode).toBe("sampled");
    expect(serializeCurvilinearScalarFieldToSceneField(parsedSampled)).toEqual(rawSampled);
  });

  it("enforces non-negative A_perp and strictly positive Tc validation", () => {
    const negAPerp = parseCurvilinearScalarField(null, -1e-13, 0, "0", "J/m");
    expect(validateCurvilinearScalarField(negAPerp, "A_perp", { nonNegative: true })).toMatch(/non-negative/i);

    const zeroAPerp = parseCurvilinearScalarField(null, 0, 0, "0", "J/m");
    expect(validateCurvilinearScalarField(zeroAPerp, "A_perp", { nonNegative: true })).toBeNull();

    const zeroTc = parseCurvilinearScalarField(null, 0, 61, "61", "K");
    expect(validateCurvilinearScalarField(zeroTc, "Tc", { strictlyPositive: true })).toMatch(/strictly positive/i);

    const emptyFn = {
      ...parseCurvilinearScalarField(null, 61, 61, "", "K"),
      mode: "function" as const,
      expr: "   ",
    };
    expect(validateCurvilinearScalarField(emptyFn, "Tc")).toMatch(/expression is required/i);
  });

  it("finds and upserts object-level aex_perp and tc material_parameter_fields without disturbing other fields", () => {
    const sceneObj = {
      id: "wrinkle_flake",
      material_parameter_fields: [
        { assignment_id: "ms_field", parameter: "ms", value: { kind: "constant", value: 1.5e5 } },
        { assignment_id: "tc_old", parameter: "Tc_field", value: { kind: "function", frame: "object", function: { outputs: ["61 + 40*exp(-x*x)"] } } },
      ],
    };
    expect(findObjectMaterialParameterField(sceneObj, "tc")).toMatchObject({ kind: "function" });
    expect(findObjectMaterialParameterField(sceneObj, "aex_perp")).toBeNull();

    const afterUpsert = upsertObjectMaterialParameterField(
      sceneObj.material_parameter_fields,
      "wrinkle_flake",
      "aex_perp",
      { kind: "function", frame: "object", unit: "J/m", function: { expression_version: "field_expr.v1", outputs: ["0.1e-12"] } },
    );
    expect(afterUpsert).toHaveLength(3);
    expect(afterUpsert.find((entry) => entry.parameter === "aex_perp")).toBeDefined();

    const afterClearTc = upsertObjectMaterialParameterField(
      afterUpsert,
      "wrinkle_flake",
      "tc",
      null,
    );
    expect(afterClearTc).toHaveLength(2);
    expect(afterClearTc.some((entry) => entry.parameter === "Tc_field" || entry.parameter === "tc")).toBe(false);
    expect(afterClearTc.some((entry) => entry.parameter === "ms")).toBe(true);
  });
});
