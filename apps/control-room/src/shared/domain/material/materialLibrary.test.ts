import { describe, expect, it } from "vitest";

import {
  materialPropertiesFromDraft,
  materialPropertiesToDraft,
  materialClassPropertiesFromDraft,
  materialClassPropertiesToDraft,
  formatMaterialSourceChange,
  materialSourceChanges,
  materialSourceStatus,
  publicationRequirement,
  resolveMaterialClass,
  stripMechanicalAndMagnetoelasticProperties,
  validateElasticBornStability,
} from "./materialLibrary";

const referenceProperties = { Aex: 1.3e-11, Dbulk: null, Dind: null, Ms: 800000, alpha: 0.01 };
const referenceSource = {
  catalog_id: "builtin:permalloy", catalog_revision: 1, name: "Permalloy Ni80Fe20", kind: "builtin" as const,
  properties: referenceProperties, references: [{ url: "https://example.org/reference" }],
};

describe("material database editing and provenance", () => {
  it("rejects blank alpha instead of silently converting it to zero", () => {
    const result = materialPropertiesFromDraft({ Ms: "8e5", Aex: "1.3e-11", alpha: "  ", Dind: "", Dbulk: "" });
    expect(result).toHaveProperty("error", expect.stringContaining("alpha"));
  });

  it("keeps missing optional coefficients separate from zero and permits signed DMI", () => {
    expect(materialPropertiesFromDraft({ Ms: "", Aex: "", alpha: "0", Dind: "-0.001", Dbulk: "0" })).toEqual({
      properties: { Ms: null, Aex: null, alpha: 0, Dind: -0.001, Dbulk: 0 },
    });
  });

  it("compares numeric values rather than their input spelling", () => {
    const result = materialPropertiesFromDraft({ Ms: " 8.0e5 ", Aex: "0.000000000013", alpha: "0.010", Dind: "", Dbulk: "" });
    expect("properties" in result).toBe(true);
    if (!("properties" in result)) return;
    expect(materialSourceChanges(result.properties, referenceSource.references, referenceSource)).toEqual([]);
    expect(materialSourceStatus(result.properties, referenceSource.references, referenceSource)).toBe("unmodified");
  });

  it("lists changed coefficients with SI units using the saved baseline without fetching its parent", () => {
    const properties = { ...referenceProperties, Ms: 900000, alpha: 0.02 };
    const changes = materialSourceChanges(properties, referenceSource.references, referenceSource);
    expect(changes.map((change) => change.key)).toEqual(["Ms", "alpha"]);
    expect(changes.map((change) => change.unit)).toEqual(["A/m", "1"]);
    expect(materialSourceStatus(properties, referenceSource.references, referenceSource)).toBe("modified");
  });

  it("treats an extra reference as a change and leaves legacy materials without a claimed source", () => {
    const references = [...referenceSource.references, { citation: "Measured sample B" }];
    expect(materialSourceChanges(referenceProperties, references, referenceSource).map((change) => change.key)).toEqual(["references"]);
    expect(materialSourceStatus(referenceProperties, references, null)).toBe("unknown");
  });
});


describe("material database validation boundaries", () => {
  const validDraft = { Ms: "8e5", Aex: "1.3e-11", alpha: "0.01", Dind: "", Dbulk: "" };

  it.each(["-0.01", "NaN", "Infinity", "1e999", "word"])("rejects invalid damping %s", (alpha) => {
    expect(materialPropertiesFromDraft({ ...validDraft, alpha })).toHaveProperty("error", expect.stringContaining("alpha"));
  });

  it.each(["0", "-1", "Infinity"])("rejects invalid nonblank Ms %s", (Ms) => {
    expect(materialPropertiesFromDraft({ ...validDraft, Ms })).toHaveProperty("error", expect.stringContaining("Ms"));
  });

  it("allows zero exchange while rejecting negative exchange", () => {
    expect(materialPropertiesFromDraft({ ...validDraft, Aex: "0" })).toHaveProperty("properties.Aex", 0);
    expect(materialPropertiesFromDraft({ ...validDraft, Aex: "-1e-11" })).toHaveProperty("error", expect.stringContaining("Aex"));
  });

  it.each(["0x100", "0b101", "8,000", "1 000"])("rejects non-decimal numeric spelling %s", (Ms) => {
    expect(materialPropertiesFromDraft({ ...validDraft, Ms })).toHaveProperty("error", expect.stringContaining("Ms"));
  });

  it("round-trips all coefficients without changing absent values or signed DMI", () => {
    const properties = { Ms: null, Aex: 0, alpha: 0, Dind: -0.001, Dbulk: null };
    expect(materialPropertiesFromDraft(materialPropertiesToDraft(properties))).toEqual({ properties });
  });
});

describe("material source differences", () => {
  it("does not invent provenance for a matching name or matching coefficients", () => {
    expect(materialSourceStatus(referenceProperties, referenceSource.references, undefined)).toBe("unknown");
    expect(materialSourceChanges(referenceProperties, referenceSource.references, undefined)).toEqual([]);
  });

  it("compares every reference field and every reference entry", () => {
    const source = { ...referenceSource, references: [{ label: "First", url: "https://example.org/one", citation: "One" }, { citation: "Two" }] };
    for (const references of [
      [{ ...source.references[0], citation: "Changed" }, source.references[1]],
      [source.references[0]],
      [source.references[0], { citation: "Changed" }],
    ]) {
      expect(materialSourceChanges(referenceProperties, references, source)).toHaveLength(1);
      expect(materialSourceChanges(referenceProperties, references, source)[0]).toHaveProperty("key", "references");
    }
    expect(source.references[1]).toEqual({ citation: "Two" });
  });

  it("normalizes absent optional coefficients and optional reference fields", () => {
    const source = { ...referenceSource, references: [{ url: "https://example.org/reference", label: null }] };
    expect(materialSourceChanges({ Ms: 800000, Aex: 1.3e-11, alpha: 0.01 }, referenceSource.references, source)).toEqual([]);
  });

  it("describes changed reference contents even when the number of entries stays the same", () => {
    const source = { ...referenceSource, references: [{ citation: "Original measurement" }] };
    const changes = materialSourceChanges(referenceProperties, [{ citation: "New measurement" }], source);
    expect(formatMaterialSourceChange(changes[0])).toBe("References: Original measurement → New measurement");
  });

  it("labels bulk and interfacial DMI differences in J/m² and preserves the saved baseline", () => {
    const changes = materialSourceChanges({ ...referenceProperties, Dind: -0.001, Dbulk: 0 }, referenceSource.references, referenceSource);
    expect(changes).toEqual([
      { key: "Dind", label: "Dind", unit: "J/m²", before: null, after: -0.001 },
      { key: "Dbulk", label: "Dbulk", unit: "J/m²", before: null, after: 0 },
    ]);
    expect(formatMaterialSourceChange(changes[1])).toBe("Dbulk: Not set → 0 J/m²");
    expect(referenceSource.properties.Dbulk).toBeNull();
  });
});

describe("material classes, Born stability, and class-aware drafts", () => {
  it("resolves omitted material_class as ferromagnet and preserves explicit classes", () => {
    expect(resolveMaterialClass(undefined)).toBe("ferromagnet");
    expect(resolveMaterialClass({ properties: referenceProperties })).toBe("ferromagnet");
    expect(resolveMaterialClass({ material_class: "magnetoelastic" })).toBe("magnetoelastic");
    expect(resolveMaterialClass({ material_class: "elastic_solid" })).toBe("elastic_solid");
  });

  it("validates Born elastic stability across all 4 crystallographic symmetries", () => {
    // Isotropic (Fused Silica)
    expect(validateElasticBornStability("isotropic", { youngs_modulus_pa: 73e9, poissons_ratio: 0.17 })).toBeNull();
    expect(validateElasticBornStability("isotropic", { youngs_modulus_pa: 0, poissons_ratio: 0.17 })).toMatch(/Young's modulus/);
    expect(validateElasticBornStability("isotropic", { youngs_modulus_pa: 73e9, poissons_ratio: 0.5 })).toMatch(/Poisson/);
    expect(validateElasticBornStability("isotropic", { youngs_modulus_pa: 73e9, poissons_ratio: -1.0 })).toMatch(/Poisson/);

    // Cubic (GGG)
    expect(validateElasticBornStability("cubic", { c11_pa: 285.7e9, c12_pa: 114.9e9, c44_pa: 90.2e9 })).toBeNull();
    expect(validateElasticBornStability("cubic", { c11_pa: 100e9, c12_pa: 110e9, c44_pa: 50e9 })).toMatch(/C11 - C12/);
    expect(validateElasticBornStability("cubic", { c11_pa: 100e9, c12_pa: -60e9, c44_pa: 50e9 })).toMatch(/C11 \+ 2/);
    expect(validateElasticBornStability("cubic", { c11_pa: 200e9, c12_pa: 100e9, c44_pa: 0 })).toMatch(/C44/);

    // Hexagonal
    expect(validateElasticBornStability("hexagonal", { c11_pa: 200e9, c12_pa: 80e9, c13_pa: 60e9, c33_pa: 220e9, c44_pa: 50e9 })).toBeNull();
    expect(validateElasticBornStability("hexagonal", { c11_pa: 100e9, c12_pa: 50e9, c13_pa: 200e9, c33_pa: 100e9, c44_pa: 50e9 })).toMatch(/2·C13²/);

    // Trigonal 3m (YZ-LiNbO3)
    expect(validateElasticBornStability("trigonal_3m", { c11_pa: 203e9, c12_pa: 53e9, c13_pa: 75e9, c14_pa: 9e9, c33_pa: 245e9, c44_pa: 60e9 })).toBeNull();
    expect(validateElasticBornStability("trigonal_3m", { c11_pa: 203e9, c12_pa: 53e9, c13_pa: 75e9, c14_pa: 70e9, c33_pa: 245e9, c44_pa: 60e9 })).toMatch(/2·C14²/);
  });

  it("round-trips elastic_solid drafts without alpha or magnetic constants", () => {
    const gggProps = {
      Ms: null,
      Aex: null,
      Dind: null,
      Dbulk: null,
      density_kg_m3: 7080,
      elastic_symmetry: "cubic" as const,
      c11_pa: 285.7e9,
      c12_pa: 114.9e9,
      c44_pa: 90.2e9,
    };
    const draft = materialClassPropertiesToDraft("elastic_solid", gggProps);
    const parsed = materialClassPropertiesFromDraft("elastic_solid", draft);
    expect(parsed).toEqual({ properties: gggProps });
    expect("alpha" in (parsed as { properties: Record<string, unknown> }).properties).toBe(false);
    expect(publicationRequirement({ material_class: "elastic_solid", properties: gggProps })).toBeNull();
  });

  it("round-trips magnetoelastic drafts and enforces isotropic symmetry compatibility", () => {
    const yigProps = {
      Ms: 140000,
      Aex: 3.7e-12,
      alpha: 0.0001,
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
      anisotropy_reference: "stress_free" as const,
      include_lattice_rotation: true,
    };
    const draft = materialClassPropertiesToDraft("magnetoelastic", yigProps);
    expect(materialClassPropertiesFromDraft("magnetoelastic", draft)).toEqual({ properties: yigProps });
    expect(publicationRequirement({ material_class: "magnetoelastic", properties: yigProps })).toBeNull();

    const invalidIsoCoupling = materialClassPropertiesFromDraft("magnetoelastic", {
      ...draft,
      magnetoelastic_kind: "isotropic",
      lambda_s: "1e-6",
    });
    expect(invalidIsoCoupling).toHaveProperty("error", expect.stringContaining("isotropic elastic symmetry"));
  });

  it("diffs mechanical and magnetoelastic property edits in materialSourceChanges", () => {
    const baseline = {
      catalog_id: "builtin:ggg",
      catalog_revision: 1,
      name: "GGG",
      kind: "builtin" as const,
      material_class: "elastic_solid" as const,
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
      references: [],
    };
    const edited = {
      ...baseline.properties,
      density_kg_m3: 7100,
      c44_pa: 91e9,
      mechanical_damping_eta_m_per_s: 250,
    };
    const changes = materialSourceChanges(edited, [], baseline);
    expect(changes.map((c) => c.key)).toEqual([
      "density_kg_m3",
      "c44_pa",
      "mechanical_damping_eta_m_per_s",
    ]);
    expect(formatMaterialSourceChange(changes[0]!)).toBe("Density ρ: 7080 → 7100 kg/m³");
    expect(formatMaterialSourceChange(changes[2]!)).toBe("Mechanical damping η: Not set → 250 s⁻¹");
  });

  it("normalizes trigonal3m alias, rejects lambda_100 on hexagonal symmetry, and strips mechanical keys", () => {
    const trigonalProps = {
      Ms: null,
      Aex: null,
      Dind: null,
      Dbulk: null,
      density_kg_m3: 4647,
      elastic_symmetry: "trigonal3m" as unknown as "trigonal_3m",
      c11_pa: 203e9,
      c12_pa: 53e9,
      c13_pa: 75e9,
      c14_pa: 9e9,
      c33_pa: 245e9,
      c44_pa: 60e9,
    };
    expect(validateElasticBornStability("trigonal3m", trigonalProps)).toBeNull();
    expect(
      publicationRequirement({ material_class: "elastic_solid", properties: trigonalProps }),
    ).toBeNull();

    expect(
      publicationRequirement({
        material_class: "magnetoelastic",
        properties: {
          Ms: 140000,
          Aex: 3.7e-12,
          alpha: 0.0001,
          density_kg_m3: 5170,
          elastic_symmetry: "hexagonal",
          c11_pa: 269e9,
          c12_pa: 107.7e9,
          c13_pa: 100e9,
          c33_pa: 269e9,
          c44_pa: 76.4e9,
          magnetoelastic_kind: "cubic",
          lambda_100: -1.44e-6,
          lambda_111: -2.8e-6,
        },
      }),
    ).toEqual({
      field: "elastic_symmetry",
      message: expect.stringContaining("cubic or isotropic elastic symmetry"),
    });

    const stripped = stripMechanicalAndMagnetoelasticProperties({
      Ms: 800000,
      Aex: 13e-12,
      alpha: 0.008,
      Dind: null,
      Dbulk: null,
      density_kg_m3: 8700,
      elastic_symmetry: "cubic",
      c11_pa: 254e9,
      mechanical_damping_eta_m_per_s: 500,
      magnetoelastic_kind: "cubic",
      b1_j_m3: 6.8e6,
    });
    expect(stripped).toEqual({
      Ms: 800000,
      Aex: 13e-12,
      alpha: 0.008,
      Dind: null,
      Dbulk: null,
    });
  });
});
