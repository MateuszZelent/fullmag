import { describe, expect, it } from "vitest";

import {
  applyParameterImportDiff,
  assessUserAnalyticalModelEntry,
  buildAnalyticalSurface3DScene,
  buildEvaluateRequest,
  buildFitRequest,
  computeParameterImportDiff,
  createDefaultAnalyticalStudyDraft,
  deserializeProjectAnalyticalModel,
  generateAnalyticalStudyPythonScript,
  parseTabularDataForFit,
  serializeProjectAnalyticalModel,
  validateManifestComposition,
  type AnalyticalModelManifestDto,
  type EvaluatedGrid2DDto,
} from "./analyticalStudyModel";

export const TEST_KITTEL_MANIFEST: AnalyticalModelManifestDto = {
  model_id: "fmr.kittel",
  model_version: "2.0.0",
  contract_version: "fullmag.analytical_model_contract.v2",
  title: "Kittel / Smit–Beljers FMR",
  short_title: "Kittel FMR",
  category: "ferromagnetic_resonance",
  summary: "Uniform ferromagnetic resonance dispersion f(H) and scalar f0.",
  formulations: [
    {
      id: "uniform_saturated",
      label: "Uniform saturated Kittel",
      description: "Aligned magnetization along B_ext.",
      equation_latex: "f_0 = \\frac{\\gamma}{2\\pi}\\sqrt{B_1 B_2}",
      is_default: true,
    },
    {
      id: "smit_beljers_equilibrium",
      label: "Smit–Beljers equilibrium",
      description: "Equilibrium angle solved on S^2.",
      equation_latex: "\\omega = \\frac{\\gamma}{M_s\\sin\\theta_0}\\sqrt{E_{\\theta\\theta}E_{\\phi\\phi}-E_{\\theta\\phi}^2}",
      is_default: false,
    },
  ],
  extensions: [
    {
      id: "demagnetization_shape",
      label: "Demagnetization tensor",
      description: "Shape demagnetization factors.",
      default_enabled: true,
    },
    {
      id: "oblique_field_tilt",
      label: "Oblique field tilt",
      description: "Out-of-plane field angle.",
      default_enabled: false,
      allowed_formulations: ["smit_beljers_equilibrium"],
    },
  ],
  forbidden_combinations: [
    {
      formulation_id: "uniform_saturated",
      conflicting_effects: ["demagnetization_shape", "oblique_field_tilt"],
      reason: "Oblique field tilt requires Smit–Beljers equilibrium formulation.",
    },
  ],
  parameters: [
    {
      id: "Ms",
      symbol: "M_s",
      latex: "M_s",
      label: "Saturation magnetization",
      si_unit: "A/m",
      display_unit: "kA/m",
      display_scale: 1e-3,
      default_value_si: 140000,
      min_si: 1,
      max_si: 3e6,
      required: true,
      fittable: true,
      group: "material",
      description: "Saturation magnetization.",
    },
    {
      id: "B_ext",
      symbol: "B_0",
      latex: "B_0",
      label: "External magnetic field",
      si_unit: "T",
      display_unit: "mT",
      display_scale: 1e3,
      default_value_si: 0.1,
      min_si: 0,
      max_si: 20,
      required: true,
      fittable: false,
      group: "field",
      description: "Applied DC magnetic field.",
    },
    {
      id: "Ku",
      symbol: "K_u",
      latex: "K_u",
      label: "Uniaxial anisotropy",
      si_unit: "J/m^3",
      display_unit: "kJ/m^3",
      display_scale: 1e-3,
      default_value_si: 0,
      required: false,
      fittable: true,
      group: "anisotropy",
      description: "First-order uniaxial anisotropy constant.",
    },
  ],
  outputs: [
    {
      kind: "f0_scalar",
      label: "FMR frequency marker f0",
      y_label: "Frequency f0",
      y_unit_si: "Hz",
      dimensionality: 0,
    },
    {
      kind: "f_of_H",
      label: "Resonance frequency f(H)",
      x_label: "External magnetic field B_ext",
      x_unit_si: "T",
      y_label: "Frequency f",
      y_unit_si: "Hz",
      dimensionality: 1,
    },
  ],
  publications: [
    {
      authors: "C. Kittel",
      title: "On the Theory of Ferromagnetic Resonance Absorption",
      journal: "Phys. Rev. 73, 155",
      year: 1948,
      doi: "10.1103/PhysRev.73.155",
      equations: ["Eq. (17)"],
    },
  ],
  presets: [
    {
      preset_id: "yig_in_plane",
      label: "YIG In-Plane Film",
      description: "Classic thin YIG film preset.",
      citation_index: 0,
      figure_ref: "Table I",
      formulation_id: "uniform_saturated",
      enabled_effects: ["demagnetization_shape"],
      parameters_si: { Ms: 140000, B_ext: 0.1, Ku: 0 },
      default_quantity: "f_of_H",
      default_sampling: { axis_x: { min: 0.01, max: 0.3, samples: 61 } },
      expected_reference_points: [
        { x_si: 0.1, y_si: 4.9e9, rel_tolerance: 1e-4, label: "100 mT" },
      ],
    },
  ],
  implementation_validation_status: "verified_publication_reproduction",
  capabilities: {
    evaluate: true,
    fit: true,
    validate: true,
    parameter_sweep: true,
  },
  documentation: {
    overview_md: "Kittel ferromagnetic resonance for thin films and ellipsoids.",
    equations: [
      {
        label: "In-plane Kittel",
        latex: "f = \\frac{\\gamma}{2\\pi}\\sqrt{B_0(B_0 + \\mu_0 M_s)}",
        description: "In-plane magnetized thin film.",
      },
    ],
    assumptions_md: "Spatially uniform precession (k = 0).",
    validation_summary_md: "Verified against Smit–Beljers 1955 reference points.",
    python_example: "fm.analysis.models.evaluate('fmr.kittel', ...)",
  },
};

export const TEST_KS_MANIFEST: AnalyticalModelManifestDto = {
  model_id: "dispersion.kalinikos_slavin",
  model_version: "2.0.0",
  contract_version: "fullmag.analytical_model_contract.v2",
  title: "Kalinikos–Slavin Dipole-Exchange Spin Waves",
  short_title: "Kalinikos–Slavin",
  category: "spin_wave_dispersion",
  summary: "Diagonal thin-film dipole-exchange spin-wave dispersion f(k) and f(kx, ky).",
  formulations: [
    {
      id: "diagonal_unpinned",
      label: "Diagonal unpinned (n = 0)",
      description: "Free surface spins.",
      equation_latex: "f(k) = \\frac{\\gamma}{2\\pi}\\sqrt{(\\omega_H + \\omega_M \\lambda^2 k^2)(\\omega_H + \\omega_M \\lambda^2 k^2 + \\omega_M F_{00})}",
      is_default: true,
    },
  ],
  extensions: [
    {
      id: "dipole_exchange",
      label: "Dipole-exchange coupling",
      description: "Kalinikos–Slavin matrix element P_00(kd).",
      default_enabled: true,
    },
  ],
  forbidden_combinations: [],
  parameters: [
    {
      id: "Ms",
      symbol: "M_s",
      latex: "M_s",
      label: "Saturation magnetization",
      si_unit: "A/m",
      display_unit: "kA/m",
      display_scale: 1e-3,
      default_value_si: 800000,
      min_si: 1,
      required: true,
      fittable: true,
      group: "material",
      description: "Saturation magnetization.",
    },
    {
      id: "Aex",
      symbol: "A_ex",
      latex: "A_{\\mathrm{ex}}",
      label: "Exchange stiffness",
      si_unit: "J/m",
      display_unit: "pJ/m",
      display_scale: 1e12,
      default_value_si: 13e-12,
      min_si: 0,
      required: true,
      fittable: true,
      group: "material",
      description: "Heisenberg exchange stiffness.",
    },
    {
      id: "thickness_m",
      symbol: "d",
      latex: "d",
      label: "Film thickness",
      si_unit: "m",
      display_unit: "nm",
      display_scale: 1e9,
      default_value_si: 50e-9,
      min_si: 1e-10,
      required: true,
      fittable: false,
      group: "geometry",
      description: "Thin-film thickness.",
    },
  ],
  outputs: [
    {
      kind: "f_of_k",
      label: "Spin-wave dispersion f(k)",
      x_label: "Wavevector k",
      x_unit_si: "rad/m",
      y_label: "Frequency f",
      y_unit_si: "Hz",
      dimensionality: 1,
    },
    {
      kind: "f_of_kx_ky",
      label: "2D dispersion surface f(kx, ky)",
      x_label: "Wavevector kx",
      x_unit_si: "rad/m",
      y_label: "Wavevector ky",
      y_unit_si: "rad/m",
      z_label: "Frequency f",
      z_unit_si: "Hz",
      dimensionality: 2,
    },
  ],
  publications: [
    {
      authors: "B. A. Kalinikos and A. N. Slavin",
      title: "Theory of dipole-exchange spin wave spectrum for ferromagnetic films",
      journal: "J. Phys. C 19, 7013",
      year: 1986,
      doi: "10.1088/0022-3719/19/35/014",
      equations: ["Eq. (45)"],
    },
  ],
  presets: [
    {
      preset_id: "ks_1986_py_50nm_de",
      label: "Permalloy 50 nm (DE)",
      description: "Damon–Eshbach geometry.",
      citation_index: 0,
      figure_ref: "Fig. 2",
      formulation_id: "diagonal_unpinned",
      enabled_effects: ["dipole_exchange"],
      parameters_si: { Ms: 800000, Aex: 13e-12, thickness_m: 50e-9 },
      default_quantity: "f_of_k",
      default_sampling: {
        axis_x: { min: 0, max: 20e6, samples: 41 },
        propagation_angle_rad: Math.PI / 2,
      },
    },
  ],
  implementation_validation_status: "verified_publication_reproduction",
  capabilities: {
    evaluate: true,
    fit: true,
    validate: true,
    parameter_sweep: true,
  },
  documentation: {
    overview_md: "Diagonal dipole-exchange spin-wave spectrum for thin films.",
    equations: [
      {
        label: "Diagonal KS dispersion",
        latex: "f(k) = \\frac{\\gamma}{2\\pi}\\sqrt{\\omega_1 \\omega_2}",
        description: "Unpinned thin-film mode.",
      },
    ],
    assumptions_md: "Thin film with negligible inter-subband hybridization.",
    validation_summary_md: "Verified against k->0 Kittel limit and 2D quadrature P_nn.",
    python_example: "fm.analysis.models.evaluate('dispersion.kalinikos_slavin', ...)",
  },
};

describe("analyticalStudyModel (Stage 1E & 1F generic manifest logic)", () => {
  it("enforces forbidden effect combinations fail-closed from manifest", () => {
    const illegal = validateManifestComposition(TEST_KITTEL_MANIFEST, "uniform_saturated", [
      "demagnetization_shape",
      "oblique_field_tilt",
    ]);
    expect(illegal.valid).toBe(false);
    expect(illegal.errors.some((e) => e.includes("Smit–Beljers"))).toBe(true);
  });

  it("computes Ferromagnet/Region parameter import diff without hiding missing values", () => {
    const draft = createDefaultAnalyticalStudyDraft(TEST_KITTEL_MANIFEST);
    const preview = computeParameterImportDiff(TEST_KITTEL_MANIFEST, draft.parametersSi, {
      sourceId: "obj_py",
      sourceKind: "ferromagnet",
      sourceLabel: "Permalloy Film",
      parametersSi: { Ms: 800000, B_ext: 0.1 },
    });
    expect(preview.changedCount).toBe(1);
    expect(preview.missingCount).toBe(1);
    expect(preview.items.find((i) => i.parameterId === "Ku")?.status).toBe(
      "missing_in_source",
    );

    const applied = applyParameterImportDiff(draft.parametersSi, preview);
    expect(applied.Ms).toBe(800000);
    expect(applied.Ku).toBe(0);
  });

  it("round-trips self-contained project model copies without requiring My Models access", () => {
    const draft = createDefaultAnalyticalStudyDraft(TEST_KS_MANIFEST);
    const snapshot = serializeProjectAnalyticalModel(
      TEST_KS_MANIFEST,
      draft,
      null,
      "model-ks-1",
      "Py 50 nm KS",
      "2026-12-30T00:00:00.000Z",
    );
    const restored = deserializeProjectAnalyticalModel(
      JSON.parse(JSON.stringify(snapshot)),
    );
    expect(restored).not.toBeNull();
    expect(restored?.manifestSnapshot.model_id).toBe("dispersion.kalinikos_slavin");
    expect(restored?.draft.parametersSi.Ms).toBe(800000);

    const evalReq = buildEvaluateRequest(restored!.draft);
    expect(evalReq.quantity).toBe("f_of_k");
    const py = generateAnalyticalStudyPythonScript(
      restored!.manifestSnapshot,
      restored!.draft,
    );
    expect(py).toContain("dispersion.kalinikos_slavin");
    expect(py).toContain("Kalinikos");
  });

  it("exports the public Python evaluate signature and preserves sampling strings, nulls and explicit empty effects", () => {
    const sampling = {
      sweep_param_id: "true null false",
      sweep_values_si: [1e-12, 0.02],
      axis_y: null,
    };
    const manifest = {
      ...TEST_KS_MANIFEST,
      title: "Test\nprint('metadata')",
    };
    const draft = { ...createDefaultAnalyticalStudyDraft(manifest), enabledEffects: [], sampling };
    const script = generateAnalyticalStudyPythonScript(manifest, draft);
    expect(script).toContain("fm.analysis.models.get_manifest(model_id)");
    expect(script).toContain('manifest.get("model_version") != "2.0.0"');
    expect(script).toContain('manifest.get("contract_version") != "fullmag.analytical_model_contract.v2"');
    expect(script).toContain('formulation="diagonal_unpinned"');
    expect(script).toContain("effects=[]");
    expect(script).toContain("parameters=parameters_si");
    expect(script).not.toMatch(/formulation_id=|enabled_effects=|parameters_si=parameters_si/);
    expect(script).not.toContain("\nprint('metadata')");
    const encoded = script.match(/^sampling = json\.loads\((.*)\)$/m);
    expect(JSON.parse(JSON.parse(encoded![1]!))).toEqual(sampling);

    for (const invalid of [
      { ...draft, parametersSi: { Ms: Number.NaN } },
      { ...draft, sampling: { sweep_values_si: [Number.POSITIVE_INFINITY] } },
      { ...draft, modelVersion: "1.0.0" },
    ]) {
      const badScript = generateAnalyticalStudyPythonScript(manifest, invalid);
      expect(badScript).toMatch(/^raise /);
      expect(badScript).not.toContain("models.evaluate");
    }
  });

  it("keeps an absent contract absent and rejects an unversioned catalog or a stale compatibility report", () => {
    const manifest = { ...TEST_KITTEL_MANIFEST, contract_version: null };
    const draft = createDefaultAnalyticalStudyDraft(manifest);
    const snapshot = serializeProjectAnalyticalModel(manifest, draft, null, "id", "sample");
    expect(snapshot.contractVersion).toBeNull();
    const entry = {
      id: "saved",
      revision: 1,
      name: "Saved",
      model_id: draft.modelId,
      model_version: draft.modelVersion,
      formulation_id: draft.formulationId,
      enabled_effects: draft.enabledEffects,
      parameters_si: draft.parametersSi,
      updated_at_ms: 0,
      record_compatibility: {
        status: "compatible" as const,
        code: "exact_match",
        original_model_id: draft.modelId,
        original_model_version: draft.modelVersion,
      },
    };
    expect(assessUserAnalyticalModelEntry(entry, [manifest]).code).toBe("unsupported_manifest_contract");
    expect(assessUserAnalyticalModelEntry(entry, [TEST_KITTEL_MANIFEST]).status).toBe("compatible");
    expect(assessUserAnalyticalModelEntry({
      ...entry,
      record_compatibility: { ...entry.record_compatibility, original_model_id: "other.model" },
    }, [TEST_KITTEL_MANIFEST]).code).toBe("inconsistent_compatibility_report");
    expect(assessUserAnalyticalModelEntry({
      ...entry,
      record_compatibility: { ...entry.record_compatibility, status: "blocked_read_only" },
    }, [TEST_KITTEL_MANIFEST]).status).toBe("blocked_read_only");
  });

  it("parses CSV/JSON fit data with unit scaling and builds Z-sorted Canvas2D 3D surfaces for surface2_d", () => {
    const parsed = parseTabularDataForFit(
      "sample_id,H_mT,f_GHz\np0,50,2.8\np1,100,4.9\np2,200,8.7",
      "csv",
    );
    expect(parsed.errors).toEqual([]);
    expect(parsed.sampleIds).toEqual(["p0", "p1", "p2"]);

    const baseDraft = createDefaultAnalyticalStudyDraft(TEST_KITTEL_MANIFEST);
    const fitDraft = {
      ...baseDraft,
      fitParameterModes: {
        ...baseDraft.fitParameterModes,
        Ms: { mode: "fit" as const, initial: 150000, lowerBound: 1e4, upperBound: 2e6 },
      },
    };
    const built = buildFitRequest(fitDraft, parsed, {
      xColumn: "H_mT",
      yColumn: "f_GHz",
      xUnitToSiFactor: 1e-3,
      yUnitToSiFactor: 1e9,
      weighting: "uniform",
    });
    expect(built.errors).toEqual([]);
    expect(built.request?.x_si).toEqual([0.05, 0.1, 0.2]);
    expect(built.request?.y_si).toEqual([2.8e9, 4.9e9, 8.7e9]);

    const grid: EvaluatedGrid2DDto = {
      branch_id: "ks_n0",
      label: "n = 0",
      x_si: [-10e6, 0, 10e6],
      y_si: [-10e6, 0, 10e6],
      z_si: [9e9, 8e9, 9e9, 10e9, 7.5e9, 10e9, 9e9, 8e9, 9e9],
    };
    const scene = buildAnalyticalSurface3DScene(grid, 480, 320, {
      azimuthDeg: -38,
      elevationDeg: 28,
      zoom: 1,
    });
    expect(scene.quads.length).toBe(4);
    expect(scene.zMin).toBe(7.5e9);
    expect(scene.zMax).toBe(10e9);
    // Verify painter's algorithm depth sorting (ascending depth)
    for (let i = 1; i < scene.quads.length; i += 1) {
      expect(scene.quads[i]!.depth).toBeGreaterThanOrEqual(scene.quads[i - 1]!.depth);
    }
  });
});
