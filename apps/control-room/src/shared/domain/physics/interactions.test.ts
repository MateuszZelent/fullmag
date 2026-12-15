import { describe, expect, it } from "vitest";

import type { SceneResource } from "@/kernel/api/apiTypes";

import {
  BACKEND_INTERACTION_IDS,
  buildObjectInteractionPatchFromDraft,
  buildStudyInteractionPatchFromDraft,
  defaultDraftForInteraction,
  draftFromObjectInteractionResource,
  findInteractionSpec,
  interactionAvailabilityForDiscretization,
  interactionSpecsForDiscretization,
  normalizeInteractionDiscretization,
  validateInteractionDraftForDiscretization,
  writableObjectInteractionIds,
} from "./interactions";

describe("physics interaction catalog", () => {
  it("lists backend interactions with explicit authoring availability", () => {
    expect(BACKEND_INTERACTION_IDS).toEqual([
      "exchange",
      "demag",
      "zeeman",
      "current_transport",
      "spin_torque",
      "interfacial_dmi",
      "rotated_interfacial_dmi",
      "bulk_dmi",
      "uniaxial_anisotropy",
      "cubic_anisotropy",
      "oersted_field",
      "elasticity",
      "magnetoelastic",
    ]);
    expect(writableObjectInteractionIds()).toEqual([
      "interfacial_dmi",
      "uniaxial_anisotropy",
      "elasticity",
      "magnetoelastic",
    ]);
    expect(findInteractionSpec("bulk_dmi")?.availability).toBe("study");
    expect(findInteractionSpec("current_transport")?.availability).toBe("study");
    expect(findInteractionSpec("spin_torque")?.availability).toBe("study");
  });

  it("keeps exchange and demag as global effective-field switches", () => {
    expect(findInteractionSpec("exchange")).toMatchObject({
      availability: "study",
      id: "exchange",
      scope: "global",
      storage: "study",
    });
    expect(findInteractionSpec("demag")).toMatchObject({
      availability: "study",
      id: "demag",
      scope: "global",
      storage: "study",
    });
  });

  it("resolves only explicitly object-scoped Exchange to the object interaction contract", () => {
    expect(findInteractionSpec("exchange", "waveguide")).toMatchObject({
      availability: "object",
      scope: "object_or_region",
      storage: "object_interaction",
    });
    expect(findInteractionSpec("exchange", null)?.storage).toBe("study");
    expect(findInteractionSpec("demag", "waveguide")?.storage).toBe("study");
    expect(buildObjectInteractionPatchFromDraft(
      defaultDraftForInteraction("exchange"), null, "waveguide",
    )).toEqual({ patch: { enabled: true, params: {}, present: true } });
  });

  it("keeps demag global and exposes the implemented and planned demag methods", () => {
    const demag = findInteractionSpec("demag");

    expect(demag).toMatchObject({
      availability: "study",
      id: "demag",
      scope: "global",
    });
    expect(demag?.fields.find((field) => field.id === "method")).toMatchObject({
      options: [
        { label: "Auto", value: "auto" },
        { label: "FEM Poisson Robin airbox", value: "poisson_robin" },
        { label: "FEM Poisson Dirichlet airbox", value: "poisson_dirichlet" },
        { label: "FEM BEM", value: "bem" },
        { label: "FEM/BEM Fredkin-Koehler (no airbox)", value: "fredkin_koehler" },
        { label: "FEM FMM", value: "fmm" },
        { label: "FDM multilayer convolution", value: "multilayer_convolution" },
      ],
      unit: null,
    });
  });

  it("filters demag methods by the resolved discretization lane", () => {
    const fdmDemag = interactionSpecsForDiscretization("fdm").find(
      (spec) => spec.id === "demag",
    );
    const femDemag = interactionSpecsForDiscretization("fem").find(
      (spec) => spec.id === "demag",
    );

    expect(fdmDemag?.fields[0]?.options?.map((option) => option.value)).toEqual([
      "auto",
      "single_grid",
      "multilayer_convolution",
    ]);
    expect(femDemag?.fields[0]?.options?.map((option) => option.value)).toEqual([
      "auto",
      "poisson_robin",
      "poisson_dirichlet",
      "bem",
      "fredkin_koehler",
      "fmm",
    ]);
    expect(
      interactionSpecsForDiscretization("fdm").some(
        (spec) => spec.id === "magnetoelastic",
      ),
    ).toBe(true);
    expect(
      interactionSpecsForDiscretization("fdm").some(
        (spec) => spec.id === "elasticity",
      ),
    ).toBe(true);
    expect(
      interactionAvailabilityForDiscretization("magnetoelastic", "fdm"),
    ).toMatchObject({ status: "supported" });
    expect(
      interactionAvailabilityForDiscretization("magnetoelastic", "fem"),
    ).toMatchObject({ status: "supported" });
    expect(
      interactionAvailabilityForDiscretization("elasticity", "fem"),
    ).toMatchObject({ status: "supported" });
    expect(interactionSpecsForDiscretization("unknown")).toEqual([]);
  });

  it("fails closed for unresolved lanes and rejects cross-lane demag patches", () => {
    expect(normalizeInteractionDiscretization("FDM")).toBe("fdm");
    expect(normalizeInteractionDiscretization("fem")).toBe("fem");
    expect(normalizeInteractionDiscretization(undefined)).toBe("unknown");
    expect(interactionAvailabilityForDiscretization("demag", "unknown")).toMatchObject({
      status: "unresolved",
    });
    expect(
      validateInteractionDraftForDiscretization(
        {
          enabled: true,
          id: "demag",
          present: true,
          values: { method: "poisson_robin" },
        },
        "fdm",
      ),
    ).toEqual({
      error:
        "Demagnetization method 'poisson_robin' is not applicable to FDM; choose auto, single_grid, or multilayer_convolution.",
    });
    expect(
      validateInteractionDraftForDiscretization(
        {
          enabled: true,
          id: "demag",
          present: true,
          values: { method: "multilayer_convolution" },
        },
        "fdm",
      ),
    ).toBeNull();
  });

  it("builds typed object interaction patches without JSON parameter text", () => {
    expect(
      buildObjectInteractionPatchFromDraft({
        enabled: true,
        id: "interfacial_dmi",
        present: true,
        values: { dind: "2.5e-3" },
      }),
    ).toEqual({
      patch: {
        enabled: true,
        params: { dind: 2.5e-3 },
        present: true,
      },
    });

    expect(
      buildObjectInteractionPatchFromDraft({
        enabled: true,
        id: "uniaxial_anisotropy",
        present: true,
        values: { axis: ["0", "0", "1"], ku1: "4e4", ku2: "2e3" },
      }),
    ).toEqual({
      patch: {
        enabled: true,
        params: { axis: [0, 0, 1], ku1: 4e4, ku2: 2e3 },
        present: true,
      },
    });

    expect(
      buildObjectInteractionPatchFromDraft({
        enabled: true,
        id: "elasticity",
        present: true,
        values: {
          symmetry: "cubic",
          density_kg_m3: "5170",
          c11_pa: "269e9",
          c12_pa: "107.7e9",
          c44_pa: "76.4e9",
        },
      }),
    ).toEqual({
      patch: {
        enabled: true,
        params: {
          density_kg_m3: 5170,
          stiffness: {
            symmetry: "cubic",
            c11_pa: 269e9,
            c12_pa: 107.7e9,
            c44_pa: 76.4e9,
          },
          damping: { kind: "none" },
          thermal_bath_enabled: false,
        },
        present: true,
      },
    });

    expect(
      buildObjectInteractionPatchFromDraft({
        enabled: true,
        id: "magnetoelastic",
        present: true,
        values: {
          law_kind: "cubic",
          b1: "3.48e5",
          b2: "6.96e5",
        },
      }),
    ).toEqual({
      patch: {
        enabled: true,
        params: {
          law: {
            kind: "cubic",
            name: "magnetoelastic",
            b1: 3.48e5,
            b2: 6.96e5,
          },
          include_lattice_rotation: true,
          include_shape_rotation: false,
          include_barnett_gyromagnetic: false,
          anisotropy_reference: "stress_free",
          shape_normal: [0, 0, 1],
        },
        present: true,
      },
    });
  });

  it("builds study patches for global demag and Zeeman field settings", () => {
    expect(
      buildStudyInteractionPatchFromDraft({
        enabled: false,
        id: "exchange",
        present: true,
        values: {},
      }),
    ).toEqual({
      patch: { study: { exchange_enabled: false } },
    });
    expect(
      buildStudyInteractionPatchFromDraft({
        enabled: false,
        id: "demag",
        present: true,
        values: { method: "poisson_robin" },
      }),
    ).toEqual({
      patch: { study: { demag_enabled: false, demag_realization: "poisson_robin" } },
    });
    expect(
      buildStudyInteractionPatchFromDraft({
        enabled: true,
        id: "zeeman",
        present: true,
        values: { field: ["0.01", "0", "-0.002"] },
      }),
    ).toEqual({
      patch: { study: { external_field: [0.01, 0, -0.002] } },
    });
    for (const d of [0.003, -0.003, 0]) {
      expect(
        buildStudyInteractionPatchFromDraft({
          enabled: true,
          id: "rotated_interfacial_dmi",
          present: true,
          values: { d: String(d) },
        }),
      ).toEqual({
        patch: { study: { rotated_interfacial_dmi: d } },
      });
    }
    for (const draft of [
      {
        enabled: false,
        id: "rotated_interfacial_dmi" as const,
        present: true,
        values: { d: "" },
      },
      {
        enabled: true,
        id: "rotated_interfacial_dmi" as const,
        present: false,
        values: { d: "" },
      },
    ]) {
      expect(buildStudyInteractionPatchFromDraft(draft)).toEqual({
        patch: { study: { rotated_interfacial_dmi: null } },
      });
    }
  });

  it("clears selected rDMI targets together with the disabled coefficient", () => {
    const scene = {
      objects: [],
      study: { rotated_interfacial_dmi: 0.004, rotated_interfacial_dmi_object_ids: ["film"] },
    } as unknown as SceneResource;
    expect(buildStudyInteractionPatchFromDraft(
      { enabled: false, id: "rotated_interfacial_dmi", present: true, values: {} }, scene,
    )).toEqual({ patch: { study: {
      rotated_interfacial_dmi: null, rotated_interfacial_dmi_object_ids: null,
    } } });
  });

  it("rejects invalid typed drafts before hitting the API", () => {
    expect(
      buildObjectInteractionPatchFromDraft({
        enabled: true,
        id: "uniaxial_anisotropy",
        present: true,
        values: { axis: ["0", "0"], ku1: "1" },
      }),
    ).toEqual({ error: "Axis must contain exactly 3 numeric values." });
    expect(
      buildObjectInteractionPatchFromDraft({
        enabled: true,
        id: "bulk_dmi",
        present: true,
        values: { d_bulk: "1e-3" },
      }),
    ).toEqual({
      error: "Bulk DMI is backend-supported but not yet writable from the control room.",
    });
  });

  it("rejects study-level rotated DMI when an object-scoped DMI is active", () => {
    for (const kind of ["interfacial_dmi", "bulk_dmi"] as const) {
      const scene = {
        objects: [
          {
            id: "free-layer",
            physics_stack: [{ kind, enabled: true }],
          },
        ],
      } as unknown as SceneResource;

      const result = buildStudyInteractionPatchFromDraft(
        {
          enabled: true,
          id: "rotated_interfacial_dmi",
          present: true,
          values: { d: "0.003" },
        },
        scene,
      );

      expect(result).toEqual({
        error:
          `Rotated interfacial DMI conflicts with active object-scoped ${kind}. ` +
          "Disable or remove the object-scoped DMI before applying the study-level term.",
      });
      expect("patch" in result).toBe(false);
    }
  });

  it("requires global Exchange for nonzero rotated DMI on open-boundary scenes", () => {
    const scene = {
      objects: [],
      study: { exchange_enabled: false },
    } as unknown as SceneResource;
    const draft = {
      enabled: true,
      id: "rotated_interfacial_dmi" as const,
      present: true,
      values: { d: "0.003" },
    };

    expect(buildStudyInteractionPatchFromDraft(draft, scene)).toEqual({
      error:
        "RotatedInterfacialDmi with open magnetic boundaries requires Exchange for the coupled natural boundary condition",
    });
    expect(
      buildStudyInteractionPatchFromDraft(
        { enabled: true, id: "rotated_interfacial_dmi", present: true, values: { d: "0" } },
        scene,
      ),
    ).toEqual({ patch: { study: { rotated_interfacial_dmi: 0 } } });
  });

  it("does not allow disabling Exchange while rotated DMI remains active", () => {
    const scene = {
      objects: [],
      study: { exchange_enabled: true, rotated_interfacial_dmi: -0.003 },
    } as unknown as SceneResource;

    expect(
      buildStudyInteractionPatchFromDraft(
        { enabled: false, id: "exchange", present: true, values: {} },
        scene,
      ),
    ).toEqual({
      error:
        "RotatedInterfacialDmi with open magnetic boundaries requires Exchange for the coupled natural boundary condition",
    });
  });

  it("treats a string or zero rotated-DMI value as present for DMI conflicts", () => {
    const zeroScene = {
      objects: [],
      study: { exchange_enabled: false, rotated_interfacial_dmi: "0" },
    } as unknown as SceneResource;
    expect(
      buildObjectInteractionPatchFromDraft(
        {
          enabled: true,
          id: "interfacial_dmi",
          present: true,
          values: { dind: "0.003" },
        },
        zeroScene,
      ),
    ).toEqual({
      error:
        "Object-scoped interfacial_dmi conflicts with active study-level rotated interfacial DMI. " +
        "Disable or remove the study-level term before applying the object-scoped DMI.",
    });
    expect(
      buildStudyInteractionPatchFromDraft(
        {
          enabled: true,
          id: "rotated_interfacial_dmi",
          present: true,
          values: { d: "0" },
        },
        zeroScene,
      ),
    ).toEqual({ patch: { study: { rotated_interfacial_dmi: 0 } } });
  });

  it("ignores active DMI entries on auxiliary scene objects", () => {
    for (const kind of ["interfacial_dmi", "bulk_dmi"] as const) {
      const scene = {
        objects: [
          {
            id: "antenna",
            physics_stack: [{ kind, enabled: true }],
            role: "antenna",
          },
        ],
        revision: 7,
        study: {},
      } as unknown as SceneResource;

      expect(
        buildStudyInteractionPatchFromDraft(
          {
            enabled: true,
            id: "rotated_interfacial_dmi",
            present: true,
            values: { d: "0.003" },
          },
          scene,
        ),
      ).toEqual({
        patch: { study: { rotated_interfacial_dmi: 0.003 } },
      });
    }
  });

  it("rejects object-scoped DMI when study-level rotated DMI is active", () => {
    const scene = {
      objects: [],
      study: { rotated_interfacial_dmi: -0.003 },
    } as unknown as SceneResource;

    for (const id of ["interfacial_dmi", "bulk_dmi"] as const) {
      const result = buildObjectInteractionPatchFromDraft(
        {
          enabled: true,
          id,
          present: true,
          values: id === "interfacial_dmi" ? { dind: "0.003" } : { d_bulk: "0.003" },
        },
        scene,
      );

      expect(result).toEqual({
        error:
          `Object-scoped ${id} conflicts with active study-level rotated interfacial DMI. ` +
          "Disable or remove the study-level term before applying the object-scoped DMI.",
      });
      expect("patch" in result).toBe(false);
    }
  });

  it("creates default drafts with documented units", () => {
    expect(defaultDraftForInteraction("zeeman")).toMatchObject({
      id: "zeeman",
      values: { field: ["0", "0", "0"] },
    });
    expect(findInteractionSpec("zeeman")?.fields[0]).toMatchObject({
      label: "B_ext",
      unit: "T",
    });
    expect(defaultDraftForInteraction("rotated_interfacial_dmi")).toMatchObject({
      id: "rotated_interfacial_dmi",
      values: { d: "0.003" },
    });
    expect(findInteractionSpec("bulk_dmi")?.fields[0]).toMatchObject({
      id: "d_bulk",
      label: "D_bulk",
      unit: "J/m^2",
    });
  });

  it("separates global uniform external field from regional field sources", () => {
    expect(findInteractionSpec("zeeman")).toMatchObject({
      availability: "study",
      id: "zeeman",
      scope: "global",
    });

    const oersted = findInteractionSpec("oersted_field");

    expect(oersted).toMatchObject({
      availability: "study",
      id: "oersted_field",
      scope: "global_or_object_or_region",
    });
    expect(oersted?.fields.find((field) => field.id === "source_mode")).toMatchObject({
      options: [
        { label: "Current transport solve region", value: "current_transport" },
        { label: "Antenna field source", value: "antenna_field_source" },
        { label: "Point source", value: "point_source" },
      ],
    });
    expect(oersted?.fields.find((field) => field.id === "region_id")).toMatchObject({
      label: "Region ID",
      unit: null,
    });
  });

  it("documents electric current and STT backend families as source-bound authoring", () => {
    const current = findInteractionSpec("current_transport");
    const stt = findInteractionSpec("spin_torque");

    expect(current).toMatchObject({
      availability: "study",
      id: "current_transport",
      scope: "global_or_object_or_region",
    });
    expect(current?.fields.find((field) => field.id === "model")).toMatchObject({
      options: [
        { label: "Prescribed current density", value: "prescribed_density" },
        { label: "Ohmic Poisson", value: "ohmic_poisson" },
      ],
    });
    expect(stt).toMatchObject({
      availability: "study",
      id: "spin_torque",
      scope: "object_or_region",
    });
    expect(stt?.fields.find((field) => field.id === "model")).toMatchObject({
      options: [
        { label: "Slonczewski STT", value: "slonczewski" },
        { label: "Zhang-Li STT", value: "zhang_li" },
        { label: "Interface CPP", value: "interface_cpp" },
        { label: "Drift diffusion", value: "drift_diffusion" },
        { label: "Spin-orbit torque", value: "spin_orbit_torque" },
      ],
    });
  });

  it("round-trips isotropic, hexagonal, anisotropic elasticity, all damping models, and isotropic/hexagonal magnetoelasticity losslessly", () => {
    const isoElParams = {
      id: "ggg_el",
      object_id: "ggg_sub",
      density_kg_m3: 7080,
      stiffness: { symmetry: "isotropic", lambda_pa: 115e9, mu_pa: 90e9 },
      crystal_rotation_so3: [
        [0, -1, 0],
        [1, 0, 0],
        [0, 0, 1],
      ],
      damping: { kind: "rayleigh", alpha_r_per_s: 1.5e6, beta_r_s: 2e-13 },
      absorbing_boundary: { kind: "ade_cfs_pml", faces: ["z-"], width_m: 50e-9 },
      thermal_bath_enabled: true,
    };
    const isoDraft = draftFromObjectInteractionResource("elasticity", isoElParams, true, true);
    expect(isoDraft.values.lambda_pa).toBe("115000000000");
    expect(isoDraft.values.mu_pa).toBe("90000000000");
    expect(buildObjectInteractionPatchFromDraft(isoDraft)).toEqual({
      patch: { enabled: true, present: true, params: isoElParams },
    });

    const hexElParams = {
      density_kg_m3: 8900,
      stiffness: {
        symmetry: "hexagonal",
        c11_pa: 307e9,
        c12_pa: 165e9,
        c13_pa: 103e9,
        c33_pa: 358e9,
        c44_pa: 75.5e9,
      },
      damping: { kind: "mass_proportional", eta_m_per_s: 5e6 },
      thermal_bath_enabled: false,
    };
    const hexDraft = draftFromObjectInteractionResource("elasticity", hexElParams, true, true);
    expect(buildObjectInteractionPatchFromDraft(hexDraft)).toEqual({
      patch: { enabled: true, present: true, params: hexElParams },
    });

    const isoMelParams = {
      id: "ni_mel",
      object_id: "ni_film",
      law: { kind: "isotropic", name: "ni_iso", lambda_s: -34e-6 },
      include_lattice_rotation: false,
      include_shape_rotation: true,
      include_barnett_gyromagnetic: false,
      anisotropy_reference: "clamped",
      shape_normal: [0, 0, 1],
    };
    const isoMelDraft = draftFromObjectInteractionResource("magnetoelastic", isoMelParams, true, true);
    expect(isoMelDraft.values.lambda_s).toBe("-0.000034");
    expect(buildObjectInteractionPatchFromDraft(isoMelDraft)).toEqual({
      patch: { enabled: true, present: true, params: isoMelParams },
    });

    const hexMelParams = {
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
      anisotropy_reference: "stress_free",
      shape_normal: [0, 0, 1],
    };
    const hexMelDraft = draftFromObjectInteractionResource("magnetoelastic", hexMelParams, true, true);
    expect(buildObjectInteractionPatchFromDraft(hexMelDraft)).toEqual({
      patch: { enabled: true, present: true, params: hexMelParams },
    });
  });

  it("emits exact fullmag-ir StiffnessTensorIR tags (trigonal3m, tetragonal4mmm, anisotropic_voigt21)", () => {
    const trig = buildObjectInteractionPatchFromDraft({
      enabled: true,
      id: "elasticity",
      present: true,
      values: {
        symmetry: "trigonal_3m",
        density_kg_m3: "4647",
        c11_pa: "203e9",
        c12_pa: "53e9",
        c13_pa: "75e9",
        c14_pa: "9e9",
        c33_pa: "245e9",
        c44_pa: "60e9",
      },
    });
    expect("patch" in trig && (trig.patch.params as { stiffness: { symmetry: string } }).stiffness.symmetry).toBe(
      "trigonal3m",
    );

    const tet = buildObjectInteractionPatchFromDraft({
      enabled: true,
      id: "elasticity",
      present: true,
      values: {
        symmetry: "tetragonal_4mmm",
        density_kg_m3: "6000",
        c11_pa: "240e9",
        c12_pa: "120e9",
        c13_pa: "110e9",
        c33_pa: "280e9",
        c44_pa: "95e9",
        c66_pa: "115e9",
      },
    });
    expect("patch" in tet && (tet.patch.params as { stiffness: { symmetry: string } }).stiffness.symmetry).toBe(
      "tetragonal4mmm",
    );

    const upper21 = Array.from({ length: 21 }, (_, idx) =>
      [0, 6, 11, 15, 18, 20].includes(idx) ? "100e9" : "0",
    );
    const aniso = buildObjectInteractionPatchFromDraft({
      enabled: true,
      id: "elasticity",
      present: true,
      values: {
        symmetry: "anisotropic_voigt_21",
        density_kg_m3: "5000",
        upper_triangle_pa: upper21,
      },
    });
    expect("patch" in aniso && (aniso.patch.params as { stiffness: { symmetry: string } }).stiffness.symmetry).toBe(
      "anisotropic_voigt21",
    );
    if ("patch" in aniso) {
      const roundTripped = draftFromObjectInteractionResource("elasticity", aniso.patch.params, true, true);
      expect(roundTripped.values.symmetry).toBe("anisotropic_voigt_21");
    }
  });
});
