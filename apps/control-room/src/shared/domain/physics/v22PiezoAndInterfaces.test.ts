import { describe, expect, it } from "vitest";

import type { SceneResource } from "@/kernel/api/apiTypes";
import { analyzeCrystalRotationSo3 } from "@/shared/domain/material/elasticMath";

import {
  buildDeleteElectricBcMergePatch,
  buildElectricBcValidationContext,
  buildUpsertElectricBcMergePatch,
  defaultElectricBc,
  ELECTRIC_BC_KINDS,
  extractSceneElectricBcs,
  parseElectricBc,
  serializeElectricBc,
  validateElectricBc,
  type ElectricBoundaryConditionIR,
} from "./electricBcAuthoring";
import {
  buildDeleteMechanicalInterfaceMergePatch,
  buildMechanicalInterfaceValidationContext,
  buildUpsertMechanicalInterfaceMergePatch,
  computeThinLayerSchoenbergStiffness,
  defaultMechanicalInterface,
  extractSceneMechanicalInterfaces,
  parseMechanicalInterface,
  serializeMechanicalInterface,
  validateMechanicalInterface,
} from "./mechanicalInterfaceAuthoring";
import {
  analyzePermittivitySpd,
  buildCanonicalPiezoelectricModuleIR,
  EPSILON_0_F_PER_M,
  findPiezoelectricPreset,
  matchPiezoelectricPresetId,
  PIEZOELECTRIC_PRESETS,
  validatePiezoelectricModuleDraft,
} from "./piezoelectricPresets";

describe("v2.2 Piezoelectric presets & Sylvester SPD verification", () => {
  it("exposes all 5 verified SI piezoelectric presets matching fullmag-py verbatim", () => {
    expect(PIEZOELECTRIC_PRESETS.map((p) => p.id)).toEqual([
      "YZ-LiNbO3",
      "128YX-LiNbO3",
      "YX-LiTaO3",
      "AlN",
      "ZnO",
    ]);

    for (const preset of PIEZOELECTRIC_PRESETS) {
      const spd = analyzePermittivitySpd(preset.epsilonSUpperFPerM);
      expect(spd.valid).toBe(true);
      expect(spd.delta1).toBeGreaterThan(0);
      expect(spd.delta2).toBeGreaterThan(0);
      expect(spd.delta3).toBeGreaterThan(0);

      expect(preset.epsilonSUpperFPerM[0]).toBeCloseTo(
        preset.epsilonRDiag[0] * EPSILON_0_F_PER_M,
        24,
      );
      expect(preset.epsilonSUpperFPerM[3]).toBeCloseTo(
        preset.epsilonRDiag[1] * EPSILON_0_F_PER_M,
        24,
      );
      expect(preset.epsilonSUpperFPerM[5]).toBeCloseTo(
        preset.epsilonRDiag[2] * EPSILON_0_F_PER_M,
        24,
      );

      if (preset.crystalRotationSo3) {
        const so3 = analyzeCrystalRotationSo3(preset.crystalRotationSo3);
        expect(so3.valid).toBe(true);
        expect(so3.det).toBeCloseTo(1, 12);
      }

      expect(
        matchPiezoelectricPresetId(
          preset.eVoigtCPerM2,
          preset.epsilonSUpperFPerM,
          preset.crystalRotationSo3,
        ),
      ).toBe(preset.id);

      const ir = buildCanonicalPiezoelectricModuleIR("sub", {
        eVoigtCPerM2: preset.eVoigtCPerM2,
        epsilonSUpperFPerM: preset.epsilonSUpperFPerM,
        freeChargeDensityCPerM3: 0,
        crystalRotationSo3: preset.crystalRotationSo3,
      });
      expect(ir.id).toBe("sub_piezoelectric");
      expect(ir.object_id).toBe("sub");
      expect(ir.e_voigt_c_per_m2).toEqual(preset.eVoigtCPerM2);
      expect(ir.epsilon_s_upper_f_per_m).toEqual(preset.epsilonSUpperFPerM);
    }

    const yz = findPiezoelectricPreset("YZ-LiNbO3")!;
    expect(yz.eVoigtCPerM2[0][4]).toBe(3.7);
    expect(yz.eVoigtCPerM2[0][5]).toBe(-2.5);
    expect(yz.eVoigtCPerM2[2][2]).toBe(1.3);
    const zno = findPiezoelectricPreset("ZnO")!;
    expect(zno.eVoigtCPerM2[2][0]).toBe(-0.573);
    expect(zno.eVoigtCPerM2[2][2]).toBe(1.32);
  });

  it("rejects non-SPD permittivity matrices via 3x3 Sylvester principal minors", () => {
    // Negative delta1 (e11 <= 0)
    expect(analyzePermittivitySpd([0, 0, 0, 1e-10, 0, 1e-10]).valid).toBe(false);
    // Negative delta2 (e11*e22 - e12^2 <= 0)
    expect(analyzePermittivitySpd([1e-10, 2e-10, 0, 1e-10, 0, 1e-10]).valid).toBe(false);
    // Positive delta1 and delta2, negative delta3 (e13 too large)
    expect(analyzePermittivitySpd([1e-10, 0, 2e-10, 1e-10, 0, 1e-10]).valid).toBe(false);
    // Non-finite rejected
    expect(
      validatePiezoelectricModuleDraft({
        eVoigtCPerM2: findPiezoelectricPreset("AlN")!.eVoigtCPerM2,
        epsilonSUpperFPerM: [Number.NaN, 0, 0, 1e-10, 0, 1e-10],
        freeChargeDensityCPerM3: 0,
      }),
    ).toMatch(/finite/i);
  });
});

describe("v2.2 Electric Boundary Conditions authoring (all 5 variants)", () => {
  const piezoScene = {
    revision: 4,
    objects: [
      { id: "linbo3", name: "LiNbO3 Substrate", role: "solid" },
      { id: "ni", name: "Ni Film", role: "magnet" },
    ],
    piezoelectric_modules: [
      {
        id: "linbo3_piezoelectric",
        object_id: "linbo3",
        e_voigt_c_per_m2: findPiezoelectricPreset("YZ-LiNbO3")!.eVoigtCPerM2,
        epsilon_s_upper_f_per_m: findPiezoelectricPreset("YZ-LiNbO3")!.epsilonSUpperFPerM,
        free_charge_density_c_per_m3: 0,
      },
    ],
    electric_bcs: [{ kind: "grounded", surface: "linbo3:z-" }],
  } as unknown as SceneResource;

  it("round-trips all 5 ElectricBoundaryConditionIR variants cleanly", () => {
    const samples: ElectricBoundaryConditionIR[] = [
      { kind: "open_circuit", surface: "linbo3:z+" },
      { kind: "grounded", surface: "linbo3:z-" },
      {
        kind: "dirichlet_potential",
        surface: "linbo3:z+",
        voltage_v: 2.5,
        voltage_phasor_v: [1.5, -0.5],
        envelope: { kind: "pulse", amplitude: 1, t_on_s: 0, t_off_s: 2e-9 },
      },
      {
        kind: "floating_electrode",
        electrode_id: "rx_pad",
        surface: "linbo3:x+",
        total_charge_c: 1e-12,
      },
      {
        kind: "idt_voltage_drive",
        drive_id: "idt_tx",
        object_id: "linbo3",
        surface: "z+",
        center_m: [0, 0, 0],
        direction: [1, 0, 0],
        pitch_m: 400e-9,
        finger_pairs: 6,
        metallization_ratio: 0.5,
        aperture_m: 1e-6,
        voltage_amplitude_v: 1.0,
        voltage_phasor_v: [1.0, 0.0],
        frequency_hz: 3.488e9,
        phase_rad: 0.25,
        bipolar: false,
        envelope: { kind: "sinc", amplitude: 1, center_s: 0.5e-9, bandwidth_hz: 5e9, offset: 0 },
      },
    ];

    const ctx = buildElectricBcValidationContext(piezoScene, null);
    for (const sample of samples) {
      expect(validateElectricBc(sample, ctx)).toBeNull();
      const serialized = serializeElectricBc(sample);
      const reparsed = parseElectricBc(serialized);
      expect(reparsed).toEqual(sample);
    }

    for (const kind of ELECTRIC_BC_KINDS) {
      const def = defaultElectricBc(kind, [], "linbo3");
      expect(def.kind).toBe(kind);
    }
  });

  it("fails closed on missing piezo module, non-piezo owner, conflicting static Dirichlet, and invalid IDT bounds", () => {
    const noPiezoScene = {
      revision: 1,
      objects: [{ id: "ni", name: "Ni", role: "magnet" }],
    } as unknown as SceneResource;
    expect(
      validateElectricBc(
        { kind: "grounded", surface: "z-" },
        buildElectricBcValidationContext(noPiezoScene),
      ),
    ).toMatch(/piezoelectric module/i);

    const ctx = buildElectricBcValidationContext(piezoScene, null);
    // Conflicting static Dirichlet vs existing grounded on linbo3:z-
    expect(
      validateElectricBc(
        { kind: "dirichlet_potential", surface: "linbo3:z-", voltage_v: 5 },
        ctx,
      ),
    ).toMatch(/conflicting dirichlet/i);
    // Non-piezo object targeted
    expect(
      validateElectricBc({ kind: "open_circuit", surface: "ni:z+" }, ctx),
    ).toMatch(/no piezoelectric module/i);
    // Invalid IDT metallization_ratio & pitch_m
    const badIdt = {
      ...(defaultElectricBc("idt_voltage_drive", [], "linbo3") as Extract<
        ElectricBoundaryConditionIR,
        { kind: "idt_voltage_drive" }
      >),
      metallization_ratio: 1.0,
    };
    expect(validateElectricBc(badIdt, ctx)).toMatch(/metallization_ratio/i);

    // Atomic upsert & delete merge patches
    const existing = extractSceneElectricBcs(piezoScene);
    const upsert = buildUpsertElectricBcMergePatch(
      existing,
      { kind: "open_circuit", surface: "linbo3:z+" },
      null,
    );
    expect(upsert.nextIndex).toBe(1);
    expect((upsert.mergePatch.electric_bcs as unknown[]).length).toBe(2);
    const del = buildDeleteElectricBcMergePatch(existing, 0);
    expect((del.mergePatch.electric_bcs as unknown[]).length).toBe(0);
  });
});

describe("v2.2 Compliant Schoenberg Linear-Slip Interfaces authoring", () => {
  const bilayerScene = {
    revision: 7,
    objects: [
      { id: "yig", name: "YIG Film", role: "magnet" },
      { id: "ggg", name: "GGG Substrate", role: "solid" },
      { id: "spacer", name: "Spacer", role: "solid" },
    ],
    elasticity_modules: [
      { id: "yig_el", object_id: "yig" },
      { id: "ggg_el", object_id: "ggg" },
    ],
    mechanical_interfaces: [
      {
        kind: "schoenberg_linear_slip",
        id: "yig_ggg_if",
        object_a: "yig",
        object_b: "ggg",
        k_n_pa_per_m: 1e18,
        k_t1_pa_per_m: 4e17,
        k_t2_pa_per_m: 4e17,
        d_n_pa_s_per_m: 1e5,
        d_t1_pa_s_per_m: 5e4,
        d_t2_pa_s_per_m: 5e4,
        normal: [0, 0, 1],
        tangent_axis: [1, 0, 0],
      },
    ],
  } as unknown as SceneResource;

  it("round-trips Schoenberg linear-slip interface and enforces SPD K, PSD D, distinct pairs, and non-collinear triad", () => {
    const extracted = extractSceneMechanicalInterfaces(bilayerScene);
    expect(extracted).toHaveLength(1);
    const iface = extracted[0]!;
    expect(parseMechanicalInterface(serializeMechanicalInterface(iface))).toEqual(iface);

    const editCtx = buildMechanicalInterfaceValidationContext(bilayerScene, "yig_ggg_if");
    expect(validateMechanicalInterface(iface, editCtx)).toBeNull();

    // Self-pair rejected
    expect(
      validateMechanicalInterface({ ...iface, object_b: "yig" }, editCtx),
    ).toMatch(/distinct object_a and object_b/i);

    // Duplicate unordered pair rejected for new draft
    const newCtx = buildMechanicalInterfaceValidationContext(bilayerScene, null);
    expect(
      validateMechanicalInterface(
        { ...iface, id: "rev_if", object_a: "ggg", object_b: "yig" },
        newCtx,
      ),
    ).toMatch(/already exists/i);

    // Object without elasticity module rejected
    expect(
      validateMechanicalInterface({ ...iface, id: "sp_if", object_b: "spacer" }, newCtx),
    ).toMatch(/no elasticity module/i);

    // Non-SPD K <= 0 rejected
    expect(validateMechanicalInterface({ ...iface, k_t1_pa_per_m: 0 }, editCtx)).toMatch(
      /strictly > 0/i,
    );
    // Negative damping D < 0 rejected
    expect(validateMechanicalInterface({ ...iface, d_n_pa_s_per_m: -1 }, editCtx)).toMatch(
      />= 0/i,
    );
    // Zero normal rejected
    expect(validateMechanicalInterface({ ...iface, normal: [0, 0, 0] }, editCtx)).toMatch(
      /non-zero/i,
    );
    // Collinear normal and tangent_axis rejected
    expect(
      validateMechanicalInterface(
        { ...iface, normal: [0, 0, 1], tangent_axis: [0, 0, -2] },
        editCtx,
      ),
    ).toMatch(/collinear/i);

    // Thin-layer helper & merge_patch upsert/delete
    const thin = computeThinLayerSchoenbergStiffness(200e9, 80e9, 10e-9);
    expect(thin?.kNPaPerM).toBeCloseTo(2e19, 0);
    expect(thin?.kTPaPerM).toBeCloseTo(8e18, 0);

    const def = defaultMechanicalInterface(extracted, "yig", "ggg");
    expect(def.id).toBe("schoenberg_if");
    const upserted = buildUpsertMechanicalInterfaceMergePatch(
      extracted,
      { ...iface, k_n_pa_per_m: 2e18 },
      "yig_ggg_if",
    );
    expect((upserted.mergePatch.mechanical_interfaces as Array<{ k_n_pa_per_m: number }>)[0]?.k_n_pa_per_m).toBe(2e18);
    const deleted = buildDeleteMechanicalInterfaceMergePatch(extracted, "yig_ggg_if");
    expect(deleted.mergePatch.mechanical_interfaces).toEqual([]);
  });
});
