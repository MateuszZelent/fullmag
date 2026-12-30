// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it } from "vitest";

import {
  ANALYZE_MODULE_REGISTRY,
  ANALYTICAL_MODEL_CONTRACT_VERSION_V2,
  createAnalysisContextStore,
  createAnalyzeWorkspaceStore,
  createDerivedDatasetRegistry,
  matchCompatibleAnalyticalModels,
} from "@/kernel/analysis";
import { analyzeShellState } from "@/kernel/layout/analyzeShellState";
import {
  toAnalyticalModelCatalogSummary,
  type AnalyticalModelManifestDto,
  type UserAnalyticalModelLibraryEntryDto,
} from "@/shared/domain/analysis/analyticalStudyModel";

import { AnalyticalModelLibraryDialog } from "./AnalyticalModelLibraryDialog";
import { AnalyzeCatalogPanel } from "./AnalyzeCatalogPanel";
import { AnalyzeCenterFallbackStage } from "./AnalyzeCenterFallbackStage";
import { AnalyzeTreePanel } from "./AnalyzeTreePanel";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

function makeManifest(
  id: string,
  title: string,
  category: AnalyticalModelManifestDto["category"],
  outputs: AnalyticalModelManifestDto["outputs"],
  version = "1.0.0",
): AnalyticalModelManifestDto {
  return {
    model_id: id,
    model_version: version,
    contract_version: ANALYTICAL_MODEL_CONTRACT_VERSION_V2,
    title,
    short_title: title,
    category,
    summary: `${title} physical reference model.`,
    formulations: [
      {
        id: "canonical",
        label: "Canonical formulation",
        description: "Primary formulation.",
        equation_latex: "f = f_0",
        is_default: true,
      },
    ],
    extensions: [
      {
        id: "core_effect",
        label: "Core coupling",
        description: "Default coupling.",
        default_enabled: true,
        parameter_ids: ["Ms"],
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
        description: "Saturation magnetization.",
      },
    ],
    outputs,
    publications: [
      {
        authors: "A. Author et al.",
        title: `${title} Theory`,
        journal: "Phys. Rev. B 100, 014401",
        year: 2024,
        doi: "10.1103/PhysRevB.100.014401",
      },
    ],
    presets: [],
    implementation_validation_status: "verified_publication_reproduction",
    capabilities: { evaluate: true, fit: true, validate: true, parameter_sweep: true },
    documentation: {
      overview_md: `${title} overview.`,
      equations: [{ label: "Governing", latex: "f(k)", description: "Main equation." }],
      assumptions_md: "Linear regime.",
      validation_summary_md: "Matches published benchmark.",
      python_example: `fm.analysis.models.evaluate("${id}")`,
    },
  };
}

const TEN_BUILTIN_MANIFESTS: readonly AnalyticalModelManifestDto[] = [
  makeManifest("fmr.kittel", "Kittel / Smit–Beljers FMR", "ferromagnetic_resonance", [
    { kind: "f_of_H", label: "f(H)", x_label: "B", x_unit_si: "T", y_label: "f", y_unit_si: "Hz", dimensionality: 1 },
    { kind: "f0_scalar", label: "f0", y_label: "f", y_unit_si: "Hz", dimensionality: 0 },
  ], "2.0.0"),
  makeManifest("dispersion.kalinikos_slavin", "Kalinikos–Slavin Diagonal", "spin_wave_dispersion", [
    { kind: "f_of_k", label: "f(k)", x_label: "k", x_unit_si: "rad/m", y_label: "f", y_unit_si: "Hz", dimensionality: 1 },
    { kind: "f0_scalar", label: "f0", y_label: "f", y_unit_si: "Hz", dimensionality: 0 },
  ], "2.0.0"),
  makeManifest("dispersion.kalinikos_slavin_matrix", "Kalinikos–Slavin Matrix", "spin_wave_dispersion", [
    { kind: "f_of_k", label: "f(k)", x_label: "k", x_unit_si: "rad/m", y_label: "f", y_unit_si: "Hz", dimensionality: 1 },
  ]),
  makeManifest("dispersion.damon_eshbach", "Damon–Eshbach MSSW", "spin_wave_dispersion", [
    { kind: "f_of_k", label: "f(k)", x_label: "k", x_unit_si: "rad/m", y_label: "f", y_unit_si: "Hz", dimensionality: 1 },
  ]),
  makeManifest("dispersion.herring_kittel", "Herring–Kittel Bulk", "spin_wave_dispersion", [
    { kind: "f_of_k", label: "f(k)", x_label: "k", x_unit_si: "rad/m", y_label: "f", y_unit_si: "Hz", dimensionality: 1 },
  ]),
  makeManifest("dispersion.exchange_only", "Exchange-Only Quadratic", "spin_wave_dispersion", [
    { kind: "f_of_k", label: "f(k)", x_label: "k", x_unit_si: "rad/m", y_label: "f", y_unit_si: "Hz", dimensionality: 1 },
  ]),
  makeManifest("coupled.saf_bilayer", "Gallardo SAF Bilayer", "coupled_magnetic_layers", [
    { kind: "f_of_k", label: "f(k)", x_label: "k", x_unit_si: "rad/m", y_label: "f", y_unit_si: "Hz", dimensionality: 1 },
    { kind: "f0_scalar", label: "f0", y_label: "f", y_unit_si: "Hz", dimensionality: 0 },
  ]),
  makeManifest("damping.gilbert", "Gilbert Linewidth", "damping_linewidth", [
    { kind: "delta_f_of_f", label: "Δf(f)", x_label: "f", x_unit_si: "Hz", y_label: "Δf", y_unit_si: "Hz", dimensionality: 1 },
  ]),
  makeManifest("damping.two_magnon_arias_mills", "Arias–Mills Two-Magnon", "damping_linewidth", [
    { kind: "delta_f_of_f", label: "Δf(f)", x_label: "f", x_unit_si: "Hz", y_label: "Δf", y_unit_si: "Hz", dimensionality: 1 },
  ]),
  makeManifest("textures.thiele_vortex_gyration", "Thiele Vortex Gyration", "magnetic_textures", [
    { kind: "f0_scalar", label: "f_G", y_label: "f", y_unit_si: "Hz", dimensionality: 0 },
    { kind: "core_orbit_xy_t", label: "Orbit", x_label: "x", x_unit_si: "m", y_label: "y", y_unit_si: "m", dimensionality: 1 },
  ]),
];

// Previously unknown 11th model delivered dynamically by API (zero frontend hardcoding!)
const DYNAMIC_ELEVENTH_MODEL = makeManifest(
  "dispersion.synthetic_magnon_polariton",
  "Synthetic Magnon-Polariton (API Dynamic)",
  "spin_wave_dispersion",
  [
    { kind: "f_of_k", label: "Polariton f(k)", x_label: "k", x_unit_si: "rad/m", y_label: "f", y_unit_si: "Hz", dimensionality: 1 },
    { kind: "f0_scalar", label: "Zero-k hybrid mode f0", y_label: "f", y_unit_si: "Hz", dimensionality: 0 },
  ],
  "1.0.0",
);

const SAMPLE_USER_MODELS: readonly UserAnalyticalModelLibraryEntryDto[] = [
  {
    id: "user:yig-saf-custom",
    revision: 1,
    name: "My YIG SAF Bilayer",
    model_id: "coupled.saf_bilayer",
    model_version: "1.0.0",
    contract_version: ANALYTICAL_MODEL_CONTRACT_VERSION_V2,
    formulation_id: "canonical",
    enabled_effects: ["core_effect"],
    parameters_si: { Ms: 140e3 },
    updated_at_ms: 1735500000000,
  },
];

describe("Stage 2 unified Analytical Model Library across all entrypoints", () => {
  it("renders all 10+ API models and My Models in Add Analysis -> Models, including an unknown dynamic 11th model", async () => {
    analyzeShellState.resetForTests();
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    const workspace = createAnalyzeWorkspaceStore();
    const context = createAnalysisContextStore();
    const manifests = [...TEN_BUILTIN_MANIFESTS, DYNAMIC_ELEVENTH_MODEL];

    try {
      await act(async () => {
        root.render(
          <AnalyzeCatalogPanel
            analyticalModelManifests={manifests}
            contextStore={context}
            initialTab="models"
            userAnalyticalModels={SAMPLE_USER_MODELS}
            workspaceStore={workspace}
          />,
        );
      });

      const cards = container.querySelectorAll("[data-catalog-analytical-model-id]");
      expect(cards.length).toBe(11);
      expect(container.textContent).toContain("Synthetic Magnon-Polariton (API Dynamic)");
      expect(container.textContent).toContain("My YIG SAF Bilayer");
      expect(workspace.get().analyticalModels.length).toBe(0);
    } finally {
      await act(async () => root.unmount());
      container.remove();
    }
  });

  it("opens shared library dialog from New Analytical Model and Analyze Tree +, and cancelling mutates 0 models/instances", async () => {
    analyzeShellState.resetForTests();
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    const workspace = createAnalyzeWorkspaceStore();
    const context = createAnalysisContextStore();

    try {
      await act(async () => {
        root.render(
          <div>
            <AnalyzeCenterFallbackStage
              contextStore={context}
              state={workspace.get()}
              workspace={workspace}
            />
            <AnalyzeTreePanel contextStore={context} workspaceStore={workspace} />
            <AnalyticalModelLibraryDialog
              contextStore={context}
              manifestsOverride={TEN_BUILTIN_MANIFESTS}
              userModelsOverride={SAMPLE_USER_MODELS}
              workspaceStore={workspace}
            />
          </div>,
        );
      });

      // Clicking "New Analytical Model" MUST open dialog, NOT hardcode Kittel!
      const newModelBtn = Array.from(container.querySelectorAll("button")).find((b) =>
        b.textContent?.includes("New Analytical Model"),
      ) as HTMLButtonElement | undefined;
      expect(newModelBtn).toBeDefined();

      await act(async () => {
        newModelBtn!.click();
      });

      expect(analyzeShellState.getSnapshot().analyticalLibraryDialog.open).toBe(true);
      expect(workspace.get().analyticalModels.length).toBe(0);
      expect(workspace.get().instances.length).toBe(0);

      // Cancel inside dialog -> 0 mutations!
      const cancelBtn = Array.from(document.body.querySelectorAll("button")).find(
        (b) => b.textContent?.trim() === "Cancel",
      ) as HTMLButtonElement | undefined;
      expect(cancelBtn).toBeDefined();
      await act(async () => {
        cancelBtn!.click();
      });

      expect(analyzeShellState.getSnapshot().analyticalLibraryDialog.open).toBe(false);
      expect(workspace.get().analyticalModels.length).toBe(0);
      expect(workspace.get().instances.length).toBe(0);
    } finally {
      await act(async () => root.unmount());
      container.remove();
    }
  });

  it("uses the declared quantity and SI dimension when attaching a newly registered model to FFT", async () => {
    analyzeShellState.resetForTests();
    const workspace = createAnalyzeWorkspaceStore();
    const host = workspace.createDraftInstance({ moduleId: "analysis.fft-spectrum", label: "FFT" });
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    try {
      await act(async () => {
        analyzeShellState.openAnalyticalLibraryDialog({
          intent: "attach-reference",
          hostInstanceId: host.instanceId,
        });
        root.render(
          <AnalyticalModelLibraryDialog
            contextStore={createAnalysisContextStore()}
            derivedRegistry={createDerivedDatasetRegistry()}
            manifestsOverride={[DYNAMIC_ELEVENTH_MODEL]}
            workspaceStore={workspace}
          />,
        );
      });
      const link = Array.from(document.body.querySelectorAll("button")).find((b) =>
        b.textContent?.includes("Add & Link to FFT"),
      );
      expect(link?.disabled).toBe(false);
      await act(async () => { link!.click(); });
      const model = workspace.get().analyticalModels[0]!;
      expect(model.samplingSpec).toEqual({ quantity: "f0_scalar" });
      expect(workspace.get().instances[0]?.analyticalRefs[0]).toMatchObject({
        bindingMode: "link",
        targetModelInstanceId: model.modelInstanceId,
        quantityKind: "f0_scalar",
      });
    } finally {
      await act(async () => root.unmount());
      container.remove();
    }
  });

  it("keeps an empty tab or unversioned catalog inert and applies the proven matrix migration before adding", async () => {
    analyzeShellState.resetForTests();
    const workspace = createAnalyzeWorkspaceStore();
    const context = createAnalysisContextStore();
    const derived = createDerivedDatasetRegistry();
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    const matrix = TEN_BUILTIN_MANIFESTS.find((m) =>
      m.model_id === "dispersion.kalinikos_slavin_matrix",
    )!;
    const target = {
      ...matrix,
      formulations: [{ ...matrix.formulations[0]!, id: "matrix_unpinned" }],
      extensions: [],
      parameters: [
        { ...matrix.parameters[0]!, id: "thickness_m", default_value_si: 1e-8, min_si: 0 },
        { ...matrix.parameters[0]!, id: "basis_modes", default_value_si: 2, min_si: 2, max_si: 16 },
      ],
    };
    const source = TEN_BUILTIN_MANIFESTS.find((m) =>
      m.model_id === "dispersion.kalinikos_slavin",
    )!;
    const legacy = {
      ...SAMPLE_USER_MODELS[0]!,
      name: "Original matrix",
      model_id: source.model_id,
      contract_version: null,
      formulation_id: "multimode_matrix",
      enabled_effects: ["exchange", "dipolar"],
      parameters_si: { thickness: 100e-9, n_modes: 4 },
    };
    const open = async (
      tab: "builtin" | "my-models",
      manifests: readonly AnalyticalModelManifestDto[],
      entries: readonly UserAnalyticalModelLibraryEntryDto[],
    ) => {
      await act(async () => {
        analyzeShellState.openAnalyticalLibraryDialog({
          intent: "add-project-model",
          initialSourceTab: tab,
          initialModelId: tab === "my-models" ? legacy.id : null,
        });
        root.render(
          <AnalyticalModelLibraryDialog
            contextStore={context}
            derivedRegistry={derived}
            key={tab}
            manifestsOverride={manifests}
            userModelsOverride={entries}
            workspaceStore={workspace}
          />,
        );
      });
      return Array.from(document.body.querySelectorAll("button")).find((b) =>
        b.textContent?.includes("Add Model to Project"),
      )!;
    };
    try {
      const unavailable = await open("builtin", [{ ...source, contract_version: null }], []);
      expect(unavailable.disabled).toBe(true);
      expect(document.body.textContent).toContain("no contract version");
      const empty = await open("my-models", [source, target], []);
      expect(empty.disabled).toBe(true);
      expect(workspace.get().analyticalModels).toHaveLength(0);

      const other = { ...legacy, id: "another", name: "Other matrix", parameters_si: { thickness: 20e-9, n_modes: 3 } };
      const add = await open("my-models", [source, target], [other, legacy]);
      const selected = document.body.querySelector("[data-library-user-model-id][aria-selected=true]");
      expect(selected?.getAttribute("data-library-user-model-id")).toBe(legacy.id);
      expect(add.disabled).toBe(false);
      await act(async () => { add.click(); });
      const created = workspace.get().analyticalModels[0]!;
      expect(created).toMatchObject({
        label: legacy.name,
        modelId: target.model_id,
        modelVersion: target.model_version,
        contractVersion: ANALYTICAL_MODEL_CONTRACT_VERSION_V2,
        formulationId: "matrix_unpinned",
        enabledEffects: [],
        presetId: null,
        recordCompatibility: { status: "proven_migration" },
        preservedOriginalRecord: legacy,
      });
      expect(created.draftParams).toEqual({ thickness_m: 100e-9, basis_modes: 4 });
    } finally {
      await act(async () => root.unmount());
      container.remove();
    }
  });

  it("separates Add Model to Project from Create Analytical Study and supports linking an unknown dynamic 11th model to FFT while filtering out incompatible hosts", async () => {
    analyzeShellState.resetForTests();
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    const workspace = createAnalyzeWorkspaceStore();
    const context = createAnalysisContextStore();
    const derived = createDerivedDatasetRegistry();
    const manifests = [...TEN_BUILTIN_MANIFESTS, DYNAMIC_ELEVENTH_MODEL];

    // Unit + quantity host filtering check:
    // - FFT Spectrum accepts f0_scalar -> matches DYNAMIC_ELEVENTH_MODEL (y_unit_si: "Hz", dim: 0)
    // - Hysteresis accepts no dispersion f_of_k/f0_scalar -> excludes DYNAMIC_ELEVENTH_MODEL
    const summaries = manifests.map((m) => toAnalyticalModelCatalogSummary(m));
    const fftDef = ANALYZE_MODULE_REGISTRY.getDefinition("analysis.fft-spectrum")!;
    const hystDef = ANALYZE_MODULE_REGISTRY.getDefinition("analysis.hysteresis")!;
    const fftMatches = matchCompatibleAnalyticalModels(
      fftDef.acceptedReferenceQuantities,
      summaries,
    );
    const hystMatches = matchCompatibleAnalyticalModels(
      hystDef.acceptedReferenceQuantities,
      summaries,
    );
    expect(fftMatches.some((m) => m.model.modelId === DYNAMIC_ELEVENTH_MODEL.model_id)).toBe(true);
    expect(hystMatches.some((m) => m.model.modelId === DYNAMIC_ELEVENTH_MODEL.model_id)).toBe(false);

    // The same plugin can expose multiple quantities, but no host may infer an undeclared marker.
    const curveOnly = {
      ...DYNAMIC_ELEVENTH_MODEL,
      outputs: DYNAMIC_ELEVENTH_MODEL.outputs.filter((o) => o.kind !== "f0_scalar"),
    };
    const curveSummary = toAnalyticalModelCatalogSummary(curveOnly);
    expect(matchCompatibleAnalyticalModels(fftDef.acceptedReferenceQuantities, [curveSummary])).toHaveLength(0);
    for (const id of ["analysis.analytical-study", "analysis.comparison"] as const) {
      const host = ANALYZE_MODULE_REGISTRY.getDefinition(id)!;
      const matches = matchCompatibleAnalyticalModels(host.acceptedReferenceQuantities, [curveSummary]);
      expect(matches[0]?.matchedQuantities).toEqual(["f_of_k"]);
    }

    // Reject a malformed model whose output declares wrong SI units for f0_scalar ("T" instead of "Hz")
    const badUnitModel = makeManifest(
      "custom.wrong_unit_model",
      "Wrong Unit Model",
      "ferromagnetic_resonance",
      [{ kind: "f0_scalar", label: "Wrong unit", y_label: "B", y_unit_si: "T", dimensionality: 0 }],
    );
    const unitCheckedMatches = matchCompatibleAnalyticalModels(
      ["f0_scalar"],
      [toAnalyticalModelCatalogSummary(badUnitModel), toAnalyticalModelCatalogSummary(DYNAMIC_ELEVENTH_MODEL)],
    );
    expect(unitCheckedMatches.map((m) => m.model.modelId)).toEqual([
      DYNAMIC_ELEVENTH_MODEL.model_id,
    ]);

    try {
      await act(async () => {
        analyzeShellState.openAnalyticalLibraryDialog({
          intent: "add-project-model",
          initialModelId: DYNAMIC_ELEVENTH_MODEL.model_id,
        });
        root.render(
          <AnalyticalModelLibraryDialog
            contextStore={context}
            derivedRegistry={derived}
            manifestsOverride={manifests}
            userModelsOverride={SAMPLE_USER_MODELS}
            workspaceStore={workspace}
          />,
        );
      });

      // 7-tab AnalyticalModelCard renders dynamically for the unknown 11th model
      expect(document.body.textContent).toContain("Synthetic Magnon-Polariton (API Dynamic)");
      expect(document.body.textContent).toContain("Overview");
      expect(document.body.textContent).toContain("Equations");
      expect(document.body.textContent).toContain("Validation");
      expect(document.body.textContent).toContain("Python");

      // Action 1: Add Model to Project (creates model ONLY, 0 study instances!)
      const addModelBtn = Array.from(document.body.querySelectorAll("button")).find((b) =>
        b.textContent?.includes("Add Model to Project"),
      ) as HTMLButtonElement | undefined;
      expect(addModelBtn).toBeDefined();
      await act(async () => {
        addModelBtn!.click();
      });

      expect(workspace.get().analyticalModels.length).toBe(1);
      expect(workspace.get().analyticalModels[0]!.modelId).toBe(DYNAMIC_ELEVENTH_MODEL.model_id);
      expect(workspace.get().instances.length).toBe(0);

      // Action 2: Link that project model to an FFT Spectrum host via attach-reference mode!
      const fftInst = workspace.createDraftInstance({
        moduleId: "analysis.fft-spectrum",
        label: "FFT · Full",
      });
      await act(async () => {
        analyzeShellState.openAnalyticalLibraryDialog({
          intent: "attach-reference",
          hostInstanceId: fftInst.instanceId,
        });
        root.render(
          <AnalyticalModelLibraryDialog
            contextStore={context}
            derivedRegistry={derived}
            manifestsOverride={manifests}
            userModelsOverride={SAMPLE_USER_MODELS}
            workspaceStore={workspace}
          />,
        );
      });

      const linkBtn = Array.from(document.body.querySelectorAll("button")).find((b) =>
        b.textContent?.includes("Link Existing Model"),
      ) as HTMLButtonElement | undefined;
      expect(linkBtn).toBeDefined();
      await act(async () => {
        linkBtn!.click();
      });

      const updatedFft = workspace.get().instances.find((i) => i.instanceId === fftInst.instanceId)!;
      expect(updatedFft.analyticalRefs.length).toBe(1);
      expect(updatedFft.analyticalRefs[0]!.bindingMode).toBe("link");
      expect(updatedFft.analyticalRefs[0]!.targetModelInstanceId).toBe(
        workspace.get().analyticalModels[0]!.modelInstanceId,
      );
      expect(updatedFft.analyticalRefs[0]!.quantityKind).toBe("f0_scalar");

      // Action 3: Create Analytical Study (creates study instance bound to model)
      await act(async () => {
        analyzeShellState.openAnalyticalLibraryDialog({
          intent: "create-study",
          initialModelId: "coupled.saf_bilayer",
        });
        root.render(
          <AnalyticalModelLibraryDialog
            contextStore={context}
            derivedRegistry={derived}
            manifestsOverride={manifests}
            userModelsOverride={SAMPLE_USER_MODELS}
            workspaceStore={workspace}
          />,
        );
      });
      const createStudyBtn = Array.from(document.body.querySelectorAll("button")).find((b) =>
        b.textContent?.includes("Create Analytical Study"),
      ) as HTMLButtonElement | undefined;
      expect(createStudyBtn).toBeDefined();
      await act(async () => {
        createStudyBtn!.click();
      });

      const studyInst = workspace
        .get()
        .instances.find((i) => i.moduleId === "analysis.analytical-study");
      expect(studyInst).toBeDefined();
      expect(studyInst!.inputBindings[0]?.kind).toBe("analytical_model");
    } finally {
      await act(async () => root.unmount());
      container.remove();
    }
  });
});
