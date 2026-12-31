import { act } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vitest";

vi.mock("echarts", () => ({
  init: vi.fn(() => ({
    dispose: vi.fn(),
    off: vi.fn(),
    on: vi.fn(),
    resize: vi.fn(),
    setOption: vi.fn(),
  })),
}));

import {
  ANALYZE_WORKSPACE_MODEL_SCHEMA_V2,
  deserializeAnalyzeWorkspaceRecords,
  deserializeAnalyzeWorkspaceSidecarDocument,
  serializeAnalyzeWorkspaceToRecords,
  serializeAnalyzeWorkspaceToSidecarDocument,
} from "@/kernel/analysis/workspace/analyzeWorkspacePersistence";
import { AnalyzeWorkspaceStore } from "@/kernel/analysis/workspace/analyzeWorkspaceStore";
import {
  ANALYTICAL_MODEL_CONTRACT_VERSION_V2,
  type AnalyticalModelInstance,
} from "@/kernel/analysis/workspace/analyzeWorkspaceTypes";
import { installSimulationPreparationTestDom } from "@/kernel/layout/simulationPreparationTestDom.test-support";
import { AnalyzeStudioInspector } from "@/modules/inspector/inspectors/results/analyze-studio/AnalyzeStudioInspector";
import {
  assessSavedAnalyticalModelRecord,
  buildDraftFromWorkspaceModel,
  type AnalyticalModelManifestDto,
  type EvaluateResultDto,
} from "@/shared/domain/analysis/analyticalStudyModel";

import {
  AnalyticalStudyWorkspace,
  type AnalyticalStudyExecutionClient,
} from "./analyticalStudyWorkspace";

const KITTEL_V2_MANIFEST: AnalyticalModelManifestDto = {
  model_id: "fmr.kittel",
  model_version: "2.0.0",
  contract_version: ANALYTICAL_MODEL_CONTRACT_VERSION_V2,
  title: "Kittel (1948) & Smit–Beljers (1955) FMR",
  short_title: "Kittel / Smit–Beljers",
  category: "ferromagnetic_resonance",
  summary: "Macrospin FMR resonance with canonical Verba–Körber ellipticity.",
  formulations: [
    {
      id: "uniform_saturated",
      label: "Kittel (uniform saturated)",
      description: "Uniform saturated thin-film / ellipsoid Kittel FMR.",
      equation_latex: "f = (\\gamma/2\\pi)\\sqrt{B_1 B_2}",
      is_default: true,
    },
    {
      id: "smit_beljers_equilibrium",
      label: "Smit–Beljers equilibrium",
      description: "Equilibrium free-energy Hessian FMR.",
      equation_latex: "f = (\\gamma/2\\pi M_s)\\sqrt{\\det H}",
      is_default: false,
    },
  ],
  extensions: [
    {
      id: "demagnetization_shape",
      label: "Demagnetization shape",
      description: "Ellipsoidal demagnetization factors.",
      default_enabled: true,
      parameter_ids: ["Nx", "Ny", "Nz"],
    },
    {
      id: "perpendicular_pma",
      label: "Perpendicular anisotropy",
      description: "Out-of-plane uniaxial anisotropy Ku_perp.",
      default_enabled: false,
      parameter_ids: ["Ku_perp"],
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
      default_value_si: 140e3,
      min_si: 1,
      max_si: 3e6,
      required: true,
      fittable: true,
      group: "Material",
      description: "Ms",
    },
    {
      id: "B_ext",
      symbol: "B_{ext}",
      latex: "B_{\\mathrm{ext}}",
      label: "External field",
      si_unit: "T",
      display_unit: "mT",
      display_scale: 1e3,
      default_value_si: 0.1,
      min_si: -20,
      max_si: 20,
      required: true,
      fittable: false,
      group: "Field",
      description: "B_ext",
    },
    {
      id: "Nx",
      symbol: "N_x",
      latex: "N_x",
      label: "Nx",
      si_unit: "1",
      display_unit: "1",
      display_scale: 1,
      default_value_si: 0,
      min_si: 0,
      max_si: 1,
      required: false,
      fittable: false,
      group: "Shape",
      visible_when_effects: ["demagnetization_shape"],
      description: "Nx",
    },
    {
      id: "Ny",
      symbol: "N_y",
      latex: "N_y",
      label: "Ny",
      si_unit: "1",
      display_unit: "1",
      display_scale: 1,
      default_value_si: 0,
      min_si: 0,
      max_si: 1,
      required: false,
      fittable: false,
      group: "Shape",
      visible_when_effects: ["demagnetization_shape"],
      description: "Ny",
    },
    {
      id: "Nz",
      symbol: "N_z",
      latex: "N_z",
      label: "Nz",
      si_unit: "1",
      display_unit: "1",
      display_scale: 1,
      default_value_si: 1,
      min_si: 0,
      max_si: 1,
      required: false,
      fittable: false,
      group: "Shape",
      visible_when_effects: ["demagnetization_shape"],
      description: "Nz",
    },
    {
      id: "Ku_perp",
      symbol: "K_u",
      latex: "K_{u,\\perp}",
      label: "PMA",
      si_unit: "J/m^3",
      display_unit: "kJ/m^3",
      display_scale: 1e-3,
      default_value_si: 0,
      min_si: -5e6,
      max_si: 5e6,
      required: false,
      fittable: true,
      group: "Anisotropy",
      visible_when_effects: ["perpendicular_pma"],
      description: "Ku_perp",
    },
  ],
  outputs: [
    {
      kind: "f_of_H",
      label: "FMR frequency f(B_ext)",
      x_label: "B_ext",
      x_unit_si: "T",
      y_label: "Frequency",
      y_unit_si: "Hz",
      dimensionality: 1,
    },
    {
      kind: "f0_scalar",
      label: "FMR frequency marker f0",
      y_label: "Frequency",
      y_unit_si: "Hz",
      dimensionality: 0,
    },
    {
      kind: "ellipticity_of_H",
      label: "Verba–Körber ellipticity ε(B_ext)",
      x_label: "B_ext",
      x_unit_si: "T",
      y_label: "Ellipticity",
      y_unit_si: "1",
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
    },
  ],
  presets: [],
  implementation_validation_status: "verified_publication_reproduction",
  capabilities: { evaluate: true, fit: true, validate: true, parameter_sweep: true },
  documentation: {
    overview_md: "Kittel FMR overview.",
    equations: [],
    assumptions_md: "Uniform macrospin.",
    validation_summary_md: "Verified.",
    python_example: "import fullmag as fm",
  },
};

const KS_V2_MANIFEST: AnalyticalModelManifestDto = {
  model_id: "dispersion.kalinikos_slavin",
  model_version: "2.0.0",
  contract_version: ANALYTICAL_MODEL_CONTRACT_VERSION_V2,
  title: "Kalinikos–Slavin (1986) Diagonal Dipole–Exchange",
  short_title: "Kalinikos–Slavin",
  category: "spin_wave_dispersion",
  summary: "Diagonal dipole-exchange dispersion f(k), f(kx,ky), vg(k), and k=0 f0.",
  formulations: [
    {
      id: "diagonal_unpinned",
      label: "Diagonal · Totally unpinned",
      description: "Unpinned spins.",
      equation_latex: "f_n(k)",
      is_default: true,
    },
    {
      id: "diagonal_pinned",
      label: "Diagonal · Totally pinned",
      description: "Pinned spins.",
      equation_latex: "f_n(k)",
      is_default: false,
    },
    {
      id: "diagonal_partial_pinning",
      label: "Diagonal · Partial Rado–Weertman",
      description: "Partial pinning.",
      equation_latex: "f_n(k)",
      is_default: false,
    },
  ],
  extensions: [
    {
      id: "dipole_exchange",
      label: "Dipole-exchange",
      description: "Dipole-exchange.",
      default_enabled: true,
      parameter_ids: ["Aex", "thickness_m"],
    },
    {
      id: "interfacial_dmi",
      label: "Interfacial DMI",
      description: "iDMI.",
      default_enabled: false,
      parameter_ids: ["D_ind"],
    },
  ],
  forbidden_combinations: [],
  parameters: [
    {
      id: "Ms",
      symbol: "M_s",
      latex: "M_s",
      label: "Ms",
      si_unit: "A/m",
      display_unit: "kA/m",
      display_scale: 1e-3,
      default_value_si: 800e3,
      min_si: 1,
      max_si: 3e6,
      required: true,
      fittable: true,
      group: "Material",
      description: "Ms",
    },
    {
      id: "Aex",
      symbol: "A_{ex}",
      latex: "A_{\\mathrm{ex}}",
      label: "Aex",
      si_unit: "J/m",
      display_unit: "pJ/m",
      display_scale: 1e12,
      default_value_si: 13e-12,
      min_si: 0,
      max_si: 2e-10,
      required: true,
      fittable: true,
      group: "Material",
      description: "Aex",
    },
    {
      id: "B_ext",
      symbol: "B_{ext}",
      latex: "B_{\\mathrm{ext}}",
      label: "B_ext",
      si_unit: "T",
      display_unit: "mT",
      display_scale: 1e3,
      default_value_si: 0.1,
      min_si: 0,
      max_si: 20,
      required: true,
      fittable: false,
      group: "Field",
      description: "B_ext",
    },
    {
      id: "thickness_m",
      symbol: "d",
      latex: "d",
      label: "Thickness",
      si_unit: "m",
      display_unit: "nm",
      display_scale: 1e9,
      default_value_si: 50e-9,
      min_si: 2e-10,
      max_si: 1e-3,
      required: true,
      fittable: false,
      group: "Geometry",
      description: "thickness_m",
    },
    {
      id: "propagation_angle_deg",
      symbol: "phi_k",
      latex: "\\varphi_k",
      label: "Propagation angle",
      si_unit: "deg",
      display_unit: "deg",
      display_scale: 1,
      default_value_si: 90,
      min_si: -180,
      max_si: 180,
      required: false,
      fittable: false,
      group: "Geometry",
      description: "propagation_angle_deg",
    },
    {
      id: "D_ind",
      symbol: "D_{ind}",
      latex: "D_{\\mathrm{ind}}",
      label: "Interfacial DMI",
      si_unit: "J/m^2",
      display_unit: "mJ/m^2",
      display_scale: 1e3,
      default_value_si: 0,
      min_si: -0.02,
      max_si: 0.02,
      required: false,
      fittable: true,
      group: "DMI",
      visible_when_effects: ["interfacial_dmi"],
      description: "D_ind",
    },
  ],
  outputs: [
    {
      kind: "f_of_k",
      label: "Dispersion f(k)",
      x_label: "k",
      x_unit_si: "rad/m",
      y_label: "Frequency",
      y_unit_si: "Hz",
      dimensionality: 1,
    },
    {
      kind: "f0_scalar",
      label: "Uniform k=0 frequency f0",
      y_label: "Frequency",
      y_unit_si: "Hz",
      dimensionality: 0,
    },
  ],
  publications: [],
  presets: [],
  implementation_validation_status: "verified_publication_reproduction",
  capabilities: { evaluate: true, fit: true, validate: true, parameter_sweep: true },
  documentation: {
    overview_md: "KS overview.",
    equations: [],
    assumptions_md: "Thin film.",
    validation_summary_md: "Verified.",
    python_example: "import fullmag as fm",
  },
};

const KS_MATRIX_V1_MANIFEST: AnalyticalModelManifestDto = {
  ...KS_V2_MANIFEST,
  model_id: "dispersion.kalinikos_slavin_matrix",
  model_version: "1.0.0",
  title: "Kalinikos–Slavin (1986) Multi-Mode Hybridization Matrix",
  short_title: "KS Matrix",
  formulations: [
    {
      id: "matrix_unpinned",
      label: "Matrix · Unpinned",
      description: "Symplectic multi-mode matrix.",
      equation_latex: "f_n(k)",
      is_default: true,
    },
  ],
  extensions: [],
  parameters: [
    ...KS_V2_MANIFEST.parameters.filter((p) => p.id !== "D_ind"),
    {
      id: "basis_modes",
      symbol: "N",
      latex: "N",
      label: "Basis modes",
      si_unit: "1",
      display_unit: "1",
      display_scale: 1,
      default_value_si: 4,
      min_si: 2,
      max_si: 16,
      required: true,
      fittable: false,
      group: "Numerical",
      description: "basis_modes",
    },
  ],
  outputs: [
    {
      kind: "f_of_k",
      label: "Multi-mode dispersion f(k)",
      x_label: "k",
      x_unit_si: "rad/m",
      y_label: "Frequency",
      y_unit_si: "Hz",
      dimensionality: 1,
    },
  ],
};

const ALL_MANIFESTS = [KITTEL_V2_MANIFEST, KS_V2_MANIFEST, KS_MATRIX_V1_MANIFEST] as const;

const SAMPLE_SAVED_RESULT: EvaluateResultDto = {
  quantity: "f0_scalar",
  payload: {
    kind: "scalar",
    branch_id: "legacy:branch:0",
    value_si: 9.42e9,
    unit_si: "Hz",
    label: "Saved legacy frequency",
  },
  provenance: {
    contract_version: "fullmag.analytical_model_contract.v1",
    model_id: "dispersion.kalinikos_slavin",
    model_version: "1.0.0",
    implementation_version: "fullmag-analytical-models/0.1.0",
    formulation_id: "multimode_matrix",
    enabled_effects: ["exchange", "dipolar", "surface_pinning"],
    effective_parameters_si: { Ms: 800e3, thickness: 100e-9, pinning_parameter: 0.5 },
    sampling: {},
    publications: [],
    implementation_validation_status: "verified_publication_reproduction",
    applicability_status: "unknown",
    input_sha256: "abc123",
  },
};

function makeModelInstance(
  overrides: Partial<AnalyticalModelInstance>,
): AnalyticalModelInstance {
  return {
    modelInstanceId: "amodel-legacy-1",
    modelId: "dispersion.kalinikos_slavin",
    modelVersion: "1.0.0",
    contractVersion: null,
    label: "Legacy 3241 KS Pinning",
    folderId: null,
    sortOrder: 0,
    formulationId: "multimode_matrix",
    enabledEffects: ["exchange", "dipolar", "surface_pinning"],
    draftParams: {
      Ms: 800e3,
      Aex: 13e-12,
      B_ext: 0.1,
      thickness: 100e-9,
      n_modes: 4,
      pinning_parameter: 0.5,
    },
    committedParams: null,
    committedSnapshot: null,
    activeAttempt: null,
    executionMode: "evaluate",
    fitParameterModes: {},
    samplingSpec: { quantity: "f_of_k" },
    computeRevision: 1,
    status: "ready",
    staleReason: null,
    resultDatasetId: "derived:legacy-ks",
    provenance: null,
    customLibraryId: null,
    presetId: null,
    presentation: { visible: true },
    lastError: null,
    createdAtIso: "2026-12-29T00:00:00Z",
    updatedAtIso: "2026-12-29T00:00:00Z",
    ...overrides,
  };
}

describe("Stage 1 fail-closed analytical model restoration & contract versioning", () => {
  it("classifies unknown model, unknown contract, Kittel v1 ellipticity, and 3241 vs 3255 KS v1 records without guessing", () => {
    const unknownModel = assessSavedAnalyticalModelRecord(
      {
        modelId: "publication.unknown_2027",
        modelVersion: "1.0.0",
        contractVersion: ANALYTICAL_MODEL_CONTRACT_VERSION_V2,
        formulationId: "default",
        enabledEffects: [],
        parametersSi: { Ms: 500e3 },
      },
      ALL_MANIFESTS,
    );
    expect(unknownModel.status).toBe("blocked_read_only");
    expect(unknownModel.code).toBe("unknown_model_id");

    const unknownContract = assessSavedAnalyticalModelRecord(
      {
        modelId: "fmr.kittel",
        modelVersion: "2.0.0",
        contractVersion: "fullmag.analytical_model_contract.v99",
        formulationId: "uniform_saturated",
        enabledEffects: ["demagnetization_shape"],
        parametersSi: { Ms: 140e3, B_ext: 0.1 },
      },
      ALL_MANIFESTS,
    );
    expect(unknownContract.status).toBe("blocked_read_only");
    expect(unknownContract.code).toBe("unknown_contract_version");

    // Kittel v1: f_of_H migrates cleanly, ellipticity_of_H is blocked read-only
    const kittelV1Fh = assessSavedAnalyticalModelRecord(
      {
        modelId: "fmr.kittel",
        modelVersion: "1.0.0",
        formulationId: "uniform_saturated",
        enabledEffects: ["demagnetization_shape"],
        parametersSi: { Ms: 140e3, B_ext: 0.1 },
        quantity: "f_of_H",
      },
      ALL_MANIFESTS,
    );
    expect(kittelV1Fh.status).toBe("proven_migration");
    expect(kittelV1Fh.migratedModelVersion).toBe("2.0.0");

    const kittelV1Ellip = assessSavedAnalyticalModelRecord(
      {
        modelId: "fmr.kittel",
        modelVersion: "1.0.0",
        formulationId: "uniform_saturated",
        enabledEffects: ["demagnetization_shape"],
        parametersSi: { Ms: 140e3, B_ext: 0.1 },
        quantity: "ellipticity_of_H",
      },
      ALL_MANIFESTS,
    );
    expect(kittelV1Ellip.status).toBe("blocked_read_only");
    expect(kittelV1Ellip.code).toBe("ambiguous_v1_kittel_ellipticity");

    // 3255 KS v1 -> proven migration to 2.0.0
    const ks3255 = assessSavedAnalyticalModelRecord(
      {
        modelId: "dispersion.kalinikos_slavin",
        modelVersion: "1.0.0",
        formulationId: "diagonal_unpinned",
        enabledEffects: ["dipole_exchange"],
        parametersSi: { Ms: 800e3, Aex: 13e-12, B_ext: 0.1, thickness_m: 50e-9 },
        quantity: "f_of_k",
      },
      ALL_MANIFESTS,
    );
    expect(ks3255.status).toBe("proven_migration");
    expect(ks3255.migratedModelId).toBe("dispersion.kalinikos_slavin");
    expect(ks3255.migratedModelVersion).toBe("2.0.0");

    // 3241 unpinned diagonal & multimode_matrix -> proven migration
    const ks3241Diag = assessSavedAnalyticalModelRecord(
      {
        modelId: "dispersion.kalinikos_slavin",
        modelVersion: "1.0.0",
        formulationId: "diagonal",
        enabledEffects: ["exchange", "dipolar"],
        parametersSi: { Ms: 800e3, Aex: 13e-12, B_ext: 0.1, thickness: 50e-9 },
        quantity: "f_of_k",
      },
      ALL_MANIFESTS,
    );
    expect(ks3241Diag.status).toBe("proven_migration");
    expect(ks3241Diag.migratedFormulationId).toBe("diagonal_unpinned");
    expect(ks3241Diag.migratedParametersSi?.thickness_m).toBe(50e-9);

    const ks3241Matrix = assessSavedAnalyticalModelRecord(
      {
        modelId: "dispersion.kalinikos_slavin",
        modelVersion: "1.0.0",
        formulationId: "multimode_matrix",
        enabledEffects: ["exchange", "dipolar"],
        parametersSi: {
          Ms: 800e3,
          Aex: 13e-12,
          B_ext: 0.1,
          thickness: 100e-9,
          n_modes: 4,
        },
        quantity: "f_of_k",
      },
      ALL_MANIFESTS,
    );
    expect(ks3241Matrix.status).toBe("proven_migration");
    expect(ks3241Matrix.migratedModelId).toBe("dispersion.kalinikos_slavin_matrix");
    expect(ks3241Matrix.migratedFormulationId).toBe("matrix_unpinned");
    expect(ks3241Matrix.migratedParametersSi?.basis_modes).toBe(4);

    // 3241 pinning or interfacial DMI -> strictly blocked read-only!
    const ks3241Pinning = assessSavedAnalyticalModelRecord(
      {
        modelId: "dispersion.kalinikos_slavin",
        modelVersion: "1.0.0",
        formulationId: "multimode_matrix",
        enabledEffects: ["exchange", "dipolar", "surface_pinning"],
        parametersSi: {
          Ms: 800e3,
          Aex: 13e-12,
          B_ext: 0.1,
          thickness: 100e-9,
          n_modes: 4,
          pinning_parameter: 0.5,
        },
        quantity: "f_of_k",
      },
      ALL_MANIFESTS,
    );
    expect(ks3241Pinning.status).toBe("blocked_read_only");
    expect(ks3241Pinning.code).toBe("incompatible_v1_kalinikos_slavin");
  });

  it("buildDraftFromWorkspaceModel preserves unknown formulation, explicit empty effects, and legacy params verbatim", () => {
    const legacy = makeModelInstance({
      formulationId: "legacy_unknown_formulation",
      enabledEffects: [],
      draftParams: { Ms: 555e3, pinning_parameter: 0.42 },
    });
    const draft = buildDraftFromWorkspaceModel(KS_V2_MANIFEST, legacy);
    expect(draft.formulationId).toBe("legacy_unknown_formulation");
    expect(draft.enabledEffects).toEqual([]);
    expect(draft.parametersSi.pinning_parameter).toBe(0.42);
    expect(draft.parametersSi.Ms).toBe(555e3);
  });

  it("renders blocked_read_only view without falling back to manifests[0], preserves saved result read-only, and triggers 0 Evaluate calls", async () => {
    const evaluateSpy = vi.fn();
    const client: AnalyticalStudyExecutionClient = {
      evaluate: evaluateSpy,
      fit: vi.fn(),
      validate: vi.fn(),
    };

    const dom = installSimulationPreparationTestDom();
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as Element);

    try {
      // Case A: Unknown model ID — MUST NOT substitute Kittel (manifests[0])!
      const unknownInstance = makeModelInstance({
        modelInstanceId: "amodel-unknown",
        modelId: "custom.missing_model",
        modelVersion: "1.0.0",
        label: "Missing Publication Model",
        formulationId: "custom_formulation",
        enabledEffects: ["custom_effect"],
        draftParams: { custom_param_si: 42 },
      });

      await act(async () => {
        root.render(
          <AnalyticalStudyWorkspace
            boundEvaluateResult={SAMPLE_SAVED_RESULT}
            boundModelInstance={unknownInstance}
            executionClient={client}
            manifests={ALL_MANIFESTS}
          />,
        );
      });

      expect(container.textContent).toContain("Blocked (Read-Only)");
      expect(container.textContent).toContain("custom.missing_model");
      expect(container.textContent).toContain("custom_param_si");
      expect(container.textContent).toContain("9.42000e+9 Hz");
      const evalButtonsA = Array.from(container.querySelectorAll("button")).filter((b) =>
        b.textContent?.includes("Evaluate"),
      );
      expect(evalButtonsA.length).toBeGreaterThan(0);
      expect((evalButtonsA[0] as HTMLButtonElement).disabled).toBe(true);
      expect(evaluateSpy).toHaveBeenCalledTimes(0);

      // Case B: Incompatible 3241 KS pinning record -> blocked read-only with preserved parameters & results
      const legacy3241Pinning = makeModelInstance({});
      await act(async () => {
        root.render(
          <AnalyticalStudyWorkspace
            boundEvaluateResult={SAMPLE_SAVED_RESULT}
            boundModelInstance={legacy3241Pinning}
            executionClient={client}
            manifests={ALL_MANIFESTS}
          />,
        );
      });

      expect(container.textContent).toContain("incompatible_v1_kalinikos_slavin");
      expect(container.textContent).toContain("pinning_parameter");
      expect(container.textContent).toContain("0.5");
      const evalButtonsB = Array.from(container.querySelectorAll("button")).filter((b) =>
        b.textContent?.includes("Evaluate"),
      );
      expect(evalButtonsB.length).toBeGreaterThan(0);
      expect((evalButtonsB[0] as HTMLButtonElement).disabled).toBe(true);

      // A provably migratable record still cannot execute its original v1 payload as v2.
      const legacyMatrix = makeModelInstance({
        enabledEffects: ["exchange", "dipolar"],
        draftParams: { Ms: 800e3, thickness: 100e-9, n_modes: 4 },
      });
      await act(async () => {
        root.render(
          <AnalyticalStudyWorkspace
            boundModelInstance={legacyMatrix}
            executionClient={client}
            manifests={ALL_MANIFESTS}
          />,
        );
      });
      expect(container.textContent).toContain("migration_required");
      expect(container.textContent).toContain("dispersion.kalinikos_slavin_matrix@1.0.0");
      expect(container.textContent).toContain("n_modes");
      expect(evaluateSpy).toHaveBeenCalledTimes(0);
    } finally {
      await act(async () => {
        root.unmount();
      });
      dom.restore();
    }
  });

  it("blocks recomputation in AnalyzeStudioInspector and preserves original blocked record verbatim across sidecar/record round-trips", async () => {
    const blockedCompatibility = assessSavedAnalyticalModelRecord(
      {
        modelId: "dispersion.kalinikos_slavin",
        modelVersion: "1.0.0",
        formulationId: "multimode_matrix",
        enabledEffects: ["exchange", "dipolar", "surface_pinning"],
        parametersSi: { Ms: 800e3, thickness: 100e-9, n_modes: 4, pinning_parameter: 0.5 },
      },
      ALL_MANIFESTS,
    );
    const originalRaw = {
      modelInstanceId: "amodel-3241-pin",
      modelId: "dispersion.kalinikos_slavin",
      modelVersion: "1.0.0",
      formulationId: "multimode_matrix",
      enabledEffects: ["exchange", "dipolar", "surface_pinning"],
      draftParams: { Ms: 800e3, thickness: 100e-9, n_modes: 4, pinning_parameter: 0.5 },
      label: "3241 Pinned Film",
    };

    const store = new AnalyzeWorkspaceStore({
      analyticalModels: [
        makeModelInstance({
          ...originalRaw,
          recordCompatibility: blockedCompatibility,
          preservedOriginalRecord: originalRaw,
        }),
      ],
      selection: { kind: "analytical-model", modelInstanceId: "amodel-3241-pin" },
    });

    // Sidecar & record round-trip must preserve the exact original legacy record verbatim
    const sidecar = serializeAnalyzeWorkspaceToSidecarDocument(store.getWorkspaceState());
    const restoredSidecar = deserializeAnalyzeWorkspaceSidecarDocument(sidecar);
    expect(restoredSidecar.analyticalModels).toHaveLength(1);
    expect(restoredSidecar.analyticalModels[0]!.formulationId).toBe("multimode_matrix");
    expect(restoredSidecar.analyticalModels[0]!.draftParams.pinning_parameter).toBe(0.5);
    expect(restoredSidecar.analyticalModels[0]!.draftParams.thickness).toBe(100e-9);

    const { records } = serializeAnalyzeWorkspaceToRecords(store.getWorkspaceState());
    expect(records[0]!.schemaVersion).toBe(ANALYZE_WORKSPACE_MODEL_SCHEMA_V2);
    const restoredRecords = deserializeAnalyzeWorkspaceRecords(records);
    expect(restoredRecords.analyticalModels[0]!.formulationId).toBe("multimode_matrix");
    expect(restoredRecords.analyticalModels[0]!.draftParams.pinning_parameter).toBe(0.5);

    // Inspector surfaces Record Compatibility separately and disables Evaluate
    const dom = installSimulationPreparationTestDom();
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as Element);
    const evalSpy = vi.fn();

    try {
      await act(async () => {
        root.render(
          <AnalyzeStudioInspector
            catalogManifests={ALL_MANIFESTS}
            workspaceStore={store}
            onEvaluateModel={evalSpy}
          />,
        );
      });
      expect(container.textContent).toContain("Read-only (Incompatible)");
      expect(container.textContent).toContain("Blocked (Read-Only)");
      const commitBar = container.querySelector('[data-slot="commit-bar-immediate-actions"]');
      const evalBtn = Array.from(commitBar?.querySelectorAll("button") ?? []).find(
        (b) => b.textContent?.trim() === "Evaluate",
      ) as HTMLButtonElement | undefined;
      expect(evalBtn).toBeDefined();
      expect(evalBtn!.disabled).toBe(true);
      expect(evalSpy).toHaveBeenCalledTimes(0);
    } finally {
      await act(async () => {
        root.unmount();
      });
      dom.restore();
    }
  });

  it("creates a migrated matrix copy and exports its actual formulation, sampling and SI parameters from the inspector", async () => {
    const original = makeModelInstance({
      enabledEffects: ["exchange", "dipolar"],
      draftParams: { Ms: 800e3, thickness: 100e-9, n_modes: 4 },
      samplingSpec: { quantity: "f_of_k", mode_index: 0, max_modes: 4 },
    });
    const store = new AnalyzeWorkspaceStore({
      analyticalModels: [original],
      selection: { kind: "analytical-model", modelInstanceId: original.modelInstanceId },
    });
    const writeText = vi.fn(async (_text: string) => undefined);
    const dom = installSimulationPreparationTestDom({ clipboard: { writeText } });
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as Element);
    const button = (label: string) => {
      const bar = container.querySelector('[data-slot="commit-bar-immediate-actions"]');
      return Array.from(bar?.querySelectorAll("button") ?? []).find(
        (b) => b.textContent?.trim() === label,
      ) as HTMLButtonElement;
    };
    try {
      await act(async () => {
        root.render(<AnalyzeStudioInspector catalogManifests={ALL_MANIFESTS} workspaceStore={store} />);
      });
      expect(button("Evaluate").disabled).toBe(true);
      expect(button("Copy Python").disabled).toBe(true);
      await act(async () => { button("Create migrated copy").click(); });
      const [old, copy] = store.get().analyticalModels;
      expect(old).toEqual(original);
      expect(copy).toMatchObject({
        modelId: KS_MATRIX_V1_MANIFEST.model_id,
        contractVersion: ANALYTICAL_MODEL_CONTRACT_VERSION_V2,
        enabledEffects: [],
        draftParams: { thickness_m: 100e-9, basis_modes: 4 },
        samplingSpec: original.samplingSpec,
        status: "draft",
        resultDatasetId: null,
      });
      expect(container.textContent).toContain("Basis modes");
      await act(async () => { button("Copy Python").click(); });
      const script = writeText.mock.calls[0]![0];
      expect(script).toContain('model_id = "dispersion.kalinikos_slavin_matrix"');
      expect(script).toContain('formulation="matrix_unpinned"');
      expect(script).toContain("effects=[]");
      expect(script).toContain('"basis_modes": 4');
      expect(script).toContain('quantity="f_of_k"');
      expect(script).toContain("max_modes");
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });

  it("blocks legacy 3241 KS migration when the required 2.0.0 target is absent", () => {
    const v1ServerManifests: readonly AnalyticalModelManifestDto[] = ALL_MANIFESTS.map((m) =>
      m.model_id === "dispersion.kalinikos_slavin" ? { ...m, model_version: "1.0.0" } : m,
    );
    const migratable3241 = assessSavedAnalyticalModelRecord(
      {
        modelId: "dispersion.kalinikos_slavin",
        modelVersion: "1.0.0",
        formulationId: "diagonal",
        enabledEffects: ["dipolar", "exchange"],
        parametersSi: {
          Ms: 140e3,
          Aex: 3.7e-12,
          B_ext: 0.1,
          thickness: 100e-9,
          propagation_angle_deg: 90,
        },
        quantity: "f_of_k",
      },
      v1ServerManifests,
    );
    expect(migratable3241.status).toBe("blocked_read_only");
    expect(migratable3241.code).toBe("unsupported_migration_target");
    expect(migratable3241.migratedParametersSi).toBeNull();

    const incompatible3241 = assessSavedAnalyticalModelRecord(
      {
        modelId: "dispersion.kalinikos_slavin",
        modelVersion: "1.0.0",
        formulationId: "multimode_matrix",
        enabledEffects: ["dipolar", "exchange", "surface_pinning"],
        parametersSi: { Ms: 140e3, thickness: 100e-9, n_modes: 4, pinning_parameter: 0.4 },
      },
      v1ServerManifests,
    );
    expect(incompatible3241.status).toBe("blocked_read_only");
    expect(incompatible3241.code).toBe("incompatible_v1_kalinikos_slavin");
  });
});
