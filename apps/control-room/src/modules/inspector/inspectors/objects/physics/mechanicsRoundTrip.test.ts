import { describe, expect, it } from "vitest";

import type { JsonObject, ObjectInteractionResource, SceneResource } from "@/kernel/api/apiTypes";

import {
  DEFAULT_VOIGT_21_UPPER_TRIANGLE_PA,
  validateStiffnessTensorSpd,
} from "./ElasticityModuleCard";
import {
  evaluatePhysicsModuleConflictOrLaneError,
  hydratePhysicsModuleBaseline,
} from "./physicsModuleHydration";
import {
  activeLaneOperationIdForModule,
  buildModuleHelpContent,
  readObjectInteractionState,
} from "./physicsShared";
import {
  buildElasticityAndMagnetoelasticObjectParams,
  buildThermalElasticAndPbcRows,
} from "./ThermalAndTransportPhysicsSpecs";

function hydrateMechanics(
  kind: "elasticity" | "magnetoelastic",
  params: JsonObject,
  scene?: SceneResource | null,
) {
  const resource: ObjectInteractionResource = {
    enabled: true,
    interaction_kind: kind,
    object_id: "yig_film",
    params,
    present: true,
    scene_revision: 1,
    session_id: "sess-1",
    storage: "object_interaction",
  };
  return hydratePhysicsModuleBaseline({
    matId: "mat_yig",
    matProperties: { Ms: 140e3, Aex: 3.7e-12 },
    moduleKind: kind,
    objectId: "yig_film",
    objectInteractionData: resource,
    objectInteractionStatus: "ready",
    physicsActivation: "active",
    physicsGraphModuleCount: 1,
    physicsGraphStatus: "ready",
    physicsModuleId: `${kind}:yig_film`,
    rawKind: kind,
    scene,
    sceneObj: { id: "yig_film", name: "YIG Film", role: "magnet" } as never,
    sceneStudy: {},
    scopeKind: "object",
    selectedGraphModule: null,
  });
}

describe("Control Room Elasticity & Magnetoelastic Inspector Round-Trip (C3, I3, I4)", () => {
  const rot90Z = [
    [0, -1, 0],
    [1, 0, 0],
    [0, 0, 1],
  ];
  const absorbingLayer = {
    kind: "ade_cfs_pml",
    faces: ["x-", "x+"],
    width_m: 100e-9,
  };
  const customViscosity21 = Array.from({ length: 21 }, (_, idx) =>
    idx === 0 || idx === 6 || idx === 11 || idx === 15 || idx === 18 || idx === 20
      ? 0.05 + idx * 0.001
      : 0,
  );
  const customVoigt21 = [...DEFAULT_VOIGT_21_UPPER_TRIANGLE_PA];
  customVoigt21[0] = 310e9;
  customVoigt21[15] = 82e9;

  const symmetryCases: readonly { name: string; stiffness: JsonObject }[] = [
    {
      name: "isotropic",
      stiffness: { symmetry: "isotropic", lambda_pa: 115e9, mu_pa: 90e9 },
    },
    {
      name: "cubic",
      stiffness: { symmetry: "cubic", c11_pa: 269e9, c12_pa: 107.7e9, c44_pa: 76.4e9 },
    },
    {
      name: "hexagonal",
      stiffness: {
        symmetry: "hexagonal",
        c11_pa: 307e9,
        c12_pa: 165e9,
        c13_pa: 103e9,
        c33_pa: 358e9,
        c44_pa: 75.5e9,
      },
    },
    {
      name: "trigonal_3m",
      stiffness: {
        symmetry: "trigonal3m",
        c11_pa: 203e9,
        c12_pa: 57.3e9,
        c13_pa: 75.2e9,
        c14_pa: 8.5e9,
        c33_pa: 242.4e9,
        c44_pa: 59.5e9,
      },
    },
    {
      name: "tetragonal_4mmm",
      stiffness: {
        symmetry: "tetragonal4mmm",
        c11_pa: 250e9,
        c12_pa: 110e9,
        c13_pa: 95e9,
        c33_pa: 280e9,
        c44_pa: 70e9,
        c66_pa: 85e9,
      },
    },
    {
      name: "orthorhombic",
      stiffness: {
        symmetry: "orthorhombic",
        c11_pa: 260e9,
        c12_pa: 100e9,
        c13_pa: 90e9,
        c22_pa: 270e9,
        c23_pa: 95e9,
        c33_pa: 290e9,
        c44_pa: 72e9,
        c55_pa: 78e9,
        c66_pa: 81e9,
      },
    },
    {
      name: "anisotropic_voigt_21",
      stiffness: {
        symmetry: "anisotropic_voigt21",
        upper_triangle_pa: customVoigt21,
      },
    },
  ];

  it("round-trips every supported elasticity symmetry losslessly and preserves SO(3) & absorbing_boundary", () => {
    for (const tc of symmetryCases) {
      const input: JsonObject = {
        id: `el_${tc.name}`,
        object_id: "yig_film",
        density_kg_m3: 5170,
        stiffness: tc.stiffness,
        crystal_rotation_so3: rot90Z,
        damping: { kind: "rayleigh", alpha_r_per_s: 1.2e6, beta_r_s: 3e-13 },
        absorbing_boundary: absorbingLayer,
        thermal_bath_enabled: true,
      };
      const draft = hydrateMechanics("elasticity", input);
      const output = buildElasticityAndMagnetoelasticObjectParams(draft);
      expect(output).toEqual(input);
    }
  });

  it("round-trips every supported mechanical damping model without silently collapsing to none", () => {
    const dampingCases: readonly JsonObject[] = [
      { kind: "none" },
      { kind: "rayleigh", alpha_r_per_s: 2.5e6, beta_r_s: 1.5e-13 },
      { kind: "mass_proportional", eta_m_per_s: 4.2e7 },
      { kind: "kelvin_voigt", viscosity_voigt_pa_s: customViscosity21 },
      {
        kind: "combined",
        eta_m_per_s: 1.5e6,
        viscosity_voigt_pa_s: customViscosity21,
      },
    ];
    for (const damping of dampingCases) {
      const input: JsonObject = {
        density_kg_m3: 5170,
        stiffness: { symmetry: "cubic", c11_pa: 269e9, c12_pa: 107.7e9, c44_pa: 76.4e9 },
        damping,
        thermal_bath_enabled: false,
      };
      const draft = hydrateMechanics("elasticity", input);
      const output = buildElasticityAndMagnetoelasticObjectParams(draft);
      expect(output).toEqual(input);
    }
  });

  it("round-trips every magnetoelastic coupling law (cubic, isotropic, hexagonal) and interactive v2.1 flags + normalized shape_normal", () => {
    const melCases: readonly JsonObject[] = [
      {
        id: "mel_cubic",
        object_id: "yig_film",
        law: { kind: "cubic", name: "yig_cubic", b1: 3.48e5, b2: 6.96e5 },
        include_lattice_rotation: true,
        include_shape_rotation: true,
        include_barnett_gyromagnetic: false,
        anisotropy_reference: "stress_free",
        shape_normal: [0, 0, 1],
      },
      {
        id: "mel_iso",
        object_id: "yig_film",
        law: { kind: "isotropic", name: "ni_iso", lambda_s: -34e-6 },
        include_lattice_rotation: false,
        include_shape_rotation: false,
        include_barnett_gyromagnetic: true,
        anisotropy_reference: "clamped",
        shape_normal: [1, 0, 0],
      },
      {
        id: "mel_hex",
        object_id: "yig_film",
        law: {
          kind: "hexagonal",
          name: "co_hex",
          b1_pa: -8.1e6,
          b2_pa: -29e6,
          b3_pa: 28.2e6,
          b4_pa: 29.4e6,
        },
        include_lattice_rotation: true,
        include_shape_rotation: false,
        include_barnett_gyromagnetic: false,
        anisotropy_reference: "clamped",
        shape_normal: [0, 1, 0],
      },
    ];
    for (const input of melCases) {
      const draft = hydrateMechanics("magnetoelastic", input);
      const output = buildElasticityAndMagnetoelasticObjectParams(draft);
      expect(output).toEqual(input);
    }

    // Live normalization of non-unit shape_normal on commit
    const nonUnitDraft = hydrateMechanics("magnetoelastic", {
      id: "mel_norm",
      object_id: "yig_film",
      law: { kind: "cubic", name: "yig_cubic", b1: 3.48e5, b2: 6.96e5 },
      include_shape_rotation: true,
      include_barnett_gyromagnetic: true,
      shape_normal: [0, 3, 4],
    });
    const normalizedOutput = buildElasticityAndMagnetoelasticObjectParams(nonUnitDraft);
    expect(normalizedOutput?.include_shape_rotation).toBe(true);
    expect(normalizedOutput?.include_barnett_gyromagnetic).toBe(true);
    expect(normalizedOutput?.shape_normal).toEqual([0, 0.6, 0.8]);

    // Zero-vector shape_normal blocks Apply when include_shape_rotation is enabled
    const badNormalDraft = hydrateMechanics("magnetoelastic", {
      id: "mel_bad_normal",
      object_id: "yig_film",
      law: { kind: "cubic", name: "yig_cubic", b1: 3.48e5, b2: 6.96e5 },
      include_shape_rotation: true,
      shape_normal: [0, 0, 0],
    });
    expect(
      evaluatePhysicsModuleConflictOrLaneError(
        badNormalDraft,
        "fem",
        null,
        [{ id: "yig_film", role: "magnet" }] as never,
        {},
      ),
    ).toMatch(/non-zero/i);
    expect(
      evaluatePhysicsModuleConflictOrLaneError(badNormalDraft, "fem", null, undefined, {}),
    ).toMatch(/role=magnet/i);
  });

  it("validates exact 6x6 Cholesky SPD across all crystal symmetries (not cubic Born check)", () => {
    const base = {
      lambdaPa: 115e9,
      muPa: 90e9,
      c11: 269e9,
      c12: 107.7e9,
      c13: 103e9,
      c14: 8.5e9,
      c22: 270e9,
      c23: 95e9,
      c33: 358e9,
      c44: 76.4e9,
      c55: 78e9,
      c66: 85e9,
      upperTrianglePa: DEFAULT_VOIGT_21_UPPER_TRIANGLE_PA,
    };

    // Valid hexagonal passes
    expect(validateStiffnessTensorSpd({ ...base, symmetry: "hexagonal" })).toBeNull();
    // Violate hexagonal Born (c11 + c12) * c33 <= 2 * c13^2 while cubic c11,c12,c44 look fine!
    expect(
      validateStiffnessTensorSpd({ ...base, symmetry: "hexagonal", c13: 400e9 }),
    ).not.toBeNull();

    // Valid trigonal_3m passes
    expect(
      validateStiffnessTensorSpd({
        ...base,
        symmetry: "trigonal_3m",
        c11: 203e9,
        c12: 57.3e9,
        c13: 75.2e9,
        c14: 8.5e9,
        c33: 242.4e9,
        c44: 59.5e9,
      }),
    ).toBeNull();
    // Violate trigonal (c11 - c12) * c44 <= 2 * c14^2
    expect(
      validateStiffnessTensorSpd({
        ...base,
        symmetry: "trigonal_3m",
        c11: 203e9,
        c12: 57.3e9,
        c13: 75.2e9,
        c14: 100e9,
        c33: 242.4e9,
        c44: 59.5e9,
      }),
    ).not.toBeNull();

    // Violate tetragonal c66 <= 0
    expect(
      validateStiffnessTensorSpd({ ...base, symmetry: "tetragonal_4mmm", c66: -5e9 }),
    ).not.toBeNull();
    // Violate orthorhombic c55 <= 0
    expect(
      validateStiffnessTensorSpd({ ...base, symmetry: "orthorhombic", c55: 0 }),
    ).not.toBeNull();
    // Violate general Voigt 21
    const badVoigt = [...DEFAULT_VOIGT_21_UPPER_TRIANGLE_PA];
    badVoigt[20] = -1e9;
    expect(
      validateStiffnessTensorSpd({
        ...base,
        symmetry: "anisotropic_voigt_21",
        upperTrianglePa: badVoigt,
      }),
    ).not.toBeNull();
  });

  it("removes duplicate B1/B2 and dead legacy rows under MagnetoelasticModuleCard (I3)", () => {
    const melDraft = hydrateMechanics("magnetoelastic", {
      law: { kind: "cubic", name: "yig_mel", b1: 3.48e5, b2: 6.96e5 },
    });
    for (const discretization of ["fdm", "fem", "unknown"] as const) {
      const rows = buildThermalElasticAndPbcRows({}, discretization);
      const visibleForMel = rows.filter((row) =>
        row.showWhen ? row.showWhen(melDraft) : true,
      );
      expect(visibleForMel).toHaveLength(1);
      expect(visibleForMel[0]?.type).toBe("custom");
    }
  });

  it("maps elasticity to interaction.elasticity and reads DSL scene.{elasticity,magnetoelastic}_modules fallback (I4)", () => {
    expect(activeLaneOperationIdForModule("elasticity")).toBe("interaction.elasticity");
    expect(activeLaneOperationIdForModule("magnetoelastic")).toBe("interaction.magnetoelastic");

    const dslScene = {
      elasticity_modules: [
        {
          id: "ggg_el",
          object_id: "ggg_sub",
          density_kg_m3: 7080,
          stiffness: { symmetry: "isotropic", lambda_pa: 115e9, mu_pa: 90e9 },
          damping: { kind: "none" },
        },
      ],
      magnetoelastic_modules: [
        {
          id: "yig_mel",
          object_id: "yig_film",
          law: { kind: "cubic", name: "yig_mel", b1: 3.48e5, b2: 6.96e5 },
        },
      ],
    } as unknown as SceneResource;

    const gggObj = { id: "ggg_sub", role: "solid", physics_stack: [] } as never;
    const yigObj = { id: "yig_film", role: "magnet", physics_stack: [] } as never;

    expect(readObjectInteractionState(gggObj, {}, null, "elasticity", dslScene)).toEqual({
      present: true,
      enabled: true,
    });
    expect(readObjectInteractionState(gggObj, {}, null, "magnetoelastic", dslScene)).toEqual({
      present: false,
      enabled: false,
    });
    expect(readObjectInteractionState(yigObj, {}, null, "magnetoelastic", dslScene)).toEqual({
      present: true,
      enabled: true,
    });
  });

  it("blocks Apply in evaluatePhysicsModuleConflictOrLaneError when elasticity tensor fails SPD or density <= 0", () => {
    const validDraft = hydrateMechanics("elasticity", {
      density_kg_m3: 5170,
      stiffness: { symmetry: "cubic", c11_pa: 269e9, c12_pa: 107.7e9, c44_pa: 76.4e9 },
      damping: { kind: "none" },
    });
    expect(
      evaluatePhysicsModuleConflictOrLaneError(validDraft, "fem", null, undefined, {}),
    ).toBeNull();

    const badSpdDraft = hydrateMechanics("elasticity", {
      density_kg_m3: 5170,
      stiffness: { symmetry: "cubic", c11_pa: 100e9, c12_pa: 150e9, c44_pa: 76.4e9 },
      damping: { kind: "none" },
    });
    expect(
      evaluatePhysicsModuleConflictOrLaneError(badSpdDraft, "fem", null, undefined, {}),
    ).toMatch(/positive definite/i);

    const badHexDraft = hydrateMechanics("elasticity", {
      density_kg_m3: 5170,
      stiffness: {
        symmetry: "hexagonal",
        c11_pa: 269e9,
        c12_pa: 107.7e9,
        c13_pa: 400e9,
        c33_pa: 358e9,
        c44_pa: 76.4e9,
      },
      damping: { kind: "none" },
    });
    expect(
      evaluatePhysicsModuleConflictOrLaneError(badHexDraft, "fdm", null, undefined, {}),
    ).toMatch(/positive definite/i);

    const badRhoDraft = hydrateMechanics("elasticity", {
      density_kg_m3: 0,
      stiffness: { symmetry: "cubic", c11_pa: 269e9, c12_pa: 107.7e9, c44_pa: 76.4e9 },
      damping: { kind: "none" },
    });
    expect(
      evaluatePhysicsModuleConflictOrLaneError(badRhoDraft, "fem", null, undefined, {}),
    ).toMatch(/density/i);
  });
});

describe("mechanics interaction help", () => {
  it("explains the coefficients in the units of the editor and distinguishes hexagonal coupling", () => {
    const help = buildModuleHelpContent("magnetoelastic", "film");
    const b2 = help.fields.find((field) => field.id === "b2");
    expect(b2?.description).toMatch(/cubic.*shear/i);
    expect(b2?.description).toMatch(/hexagonal.*basal/i);
    expect(b2?.unit).toBe("MJ/m³");
    expect(help.fields.map(({ id }) => id)).toEqual(expect.arrayContaining([
      "anisotropy_reference", "include_lattice_rotation", "shape_normal",
    ]));
  });

  it("separates mechanical losses from the bath and explains electrical and orientation inputs", () => {
    const elastic = buildModuleHelpContent("elasticity", "slab");
    const piezo = buildModuleHelpContent("piezoelectricity", "slab");
    expect(elastic.fields.map(({ id }) => id)).toEqual(expect.arrayContaining([
      "kinematics", "damping", "thermal_bath_enabled", "absorbing_boundary", "crystal_rotation_so3",
    ]));
    expect(piezo.fields.map(({ unit }) => unit)).toEqual(expect.arrayContaining(["C/m²", "F/m", "C/m³"]));
    expect(piezo.fields.find(({ id }) => id === "crystal_rotation_so3")?.description).toMatch(/inherit/i);
    expect(piezo.docsPage).toBeTruthy();
    for (const kind of ["magnetoelastic", "elasticity", "piezoelectricity"]) {
      const fields = buildModuleHelpContent(kind, "slab").fields;
      expect(new Set(fields.map(({ id }) => id)).size).toBe(fields.length);
      expect(fields.every(({ label, description }) => label.length > 0 && description.length > 0)).toBe(true);
    }
  });
});
