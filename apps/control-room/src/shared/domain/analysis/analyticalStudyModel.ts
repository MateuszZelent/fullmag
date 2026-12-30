import type { DerivedDatasetRecipeRef } from "@/kernel/analysis/analysisContextTypes";
import type {
  AnalyticalModelApplicabilityStatus,
  AnalyticalModelCatalogSummary,
  AnalyticalModelInstance,
  AnalyticalModelValidationStatus,
  AnalyticalQuantityKind,
  FitParameterMode,
  ScientificModelProvenance,
} from "@/kernel/analysis/workspace/analyzeWorkspaceTypes";
import { minMaxFinite } from "@/shared/charts/ScientificEChart";

// ============================================================================
// 1. CANONICAL WIRE DTOs (1:1 parity with fullmag-analytical-models & API v2)
// ============================================================================

export type AnalyticalModelCategoryDto =
  | "ferromagnetic_resonance"
  | "spin_wave_dispersion"
  | "coupled_magnetic_layers"
  | "damping_linewidth"
  | "magnetic_textures"
  | "nonlinear_dynamics";

export interface ModelFormulationDescriptorDto {
  readonly id: string;
  readonly label: string;
  readonly description: string;
  readonly equation_latex: string;
  readonly is_default: boolean;
}

export interface ModelExtensionDescriptorDto {
  readonly id: string;
  readonly label: string;
  readonly description: string;
  readonly default_enabled: boolean;
  readonly parameter_ids?: readonly string[];
  readonly allowed_formulations?: readonly string[];
}

export interface ForbiddenCompositionRuleDto {
  readonly formulation_id?: string | null;
  readonly conflicting_effects: readonly string[];
  readonly reason: string;
}

export interface ParameterDescriptorDto {
  readonly id: string;
  readonly symbol: string;
  readonly latex: string;
  readonly label: string;
  readonly si_unit: string;
  readonly display_unit: string;
  readonly display_scale: number;
  readonly default_value_si: number;
  readonly min_si?: number | null;
  readonly max_si?: number | null;
  readonly required: boolean;
  readonly fittable: boolean;
  readonly group: string;
  readonly visible_when_effects?: readonly string[];
  readonly description: string;
}

export interface AnalyticalQuantityDescriptorDto {
  readonly kind: AnalyticalQuantityKind;
  readonly label: string;
  readonly x_label?: string | null;
  readonly x_unit_si?: string | null;
  readonly y_label: string;
  readonly y_unit_si: string;
  readonly z_label?: string | null;
  readonly z_unit_si?: string | null;
  readonly dimensionality: number;
}

export interface PublicationCitationDto {
  readonly authors: string;
  readonly title: string;
  readonly journal: string;
  readonly year: number;
  readonly doi?: string | null;
  readonly equations?: readonly string[];
}

export interface PresetReferencePointDto {
  readonly x_si: number;
  readonly y_si: number;
  readonly rel_tolerance: number;
  readonly label: string;
  readonly branch_id?: string | null;
  readonly mode_id?: string | null;
  readonly sample_id?: string | null;
}

export interface AxisSamplingSpecDto {
  readonly min: number;
  readonly max: number;
  readonly samples: number;
  readonly explicit_values?: readonly number[] | null;
}

export interface SamplingSpecDto {
  readonly axis_x?: AxisSamplingSpecDto | null;
  readonly axis_y?: AxisSamplingSpecDto | null;
  readonly propagation_angle_rad?: number | null;
  readonly mode_index?: number | null;
  readonly max_modes?: number | null;
  readonly sweep_param_id?: string | null;
  readonly sweep_values_si?: readonly number[];
}

export interface PublicationPresetDto {
  readonly preset_id: string;
  readonly label: string;
  readonly description: string;
  readonly citation_index: number;
  readonly figure_ref: string;
  readonly formulation_id: string;
  readonly enabled_effects: readonly string[];
  readonly parameters_si: Readonly<Record<string, number>>;
  readonly default_quantity: AnalyticalQuantityKind;
  readonly default_sampling: SamplingSpecDto;
  readonly expected_reference_points?: readonly PresetReferencePointDto[];
}

export interface ModelCapabilitiesDto {
  readonly evaluate: boolean;
  readonly fit: boolean;
  readonly validate: boolean;
  readonly parameter_sweep: boolean;
}

export interface EquationDocDto {
  readonly label: string;
  readonly latex: string;
  readonly description: string;
}

export interface ModelDocumentationDto {
  readonly overview_md: string;
  readonly equations: readonly EquationDocDto[];
  readonly assumptions_md: string;
  readonly validation_summary_md: string;
  readonly python_example: string;
}

export interface AnalyticalModelManifestDto {
  readonly model_id: string;
  readonly model_version: string;
  readonly title: string;
  readonly short_title: string;
  readonly category: AnalyticalModelCategoryDto;
  readonly summary: string;
  readonly formulations: readonly ModelFormulationDescriptorDto[];
  readonly extensions: readonly ModelExtensionDescriptorDto[];
  readonly forbidden_combinations: readonly ForbiddenCompositionRuleDto[];
  readonly parameters: readonly ParameterDescriptorDto[];
  readonly outputs: readonly AnalyticalQuantityDescriptorDto[];
  readonly publications: readonly PublicationCitationDto[];
  readonly presets: readonly PublicationPresetDto[];
  readonly implementation_validation_status: AnalyticalModelValidationStatus;
  readonly capabilities: ModelCapabilitiesDto;
  readonly documentation: ModelDocumentationDto;
}

export interface UserAnalyticalModelEntryDto {
  readonly id: string;
  readonly revision: number;
  readonly name: string;
  readonly model_id: string;
  readonly model_version: string;
  readonly formulation_id: string;
  readonly enabled_effects: readonly string[];
  readonly parameters_si: Readonly<Record<string, number>>;
  readonly notes?: string | null;
  readonly tags?: readonly string[];
  readonly updated_at_ms: number;
}

export interface UserAnalyticalModelWriteRequestDto {
  readonly id?: string | null;
  readonly name: string;
  readonly model_id: string;
  readonly model_version: string;
  readonly formulation_id: string;
  readonly enabled_effects?: readonly string[];
  readonly parameters_si?: Readonly<Record<string, number>>;
  readonly notes?: string | null;
  readonly tags?: readonly string[];
}

export interface UserAnalyticalModelMutationDto extends UserAnalyticalModelEntryDto {
  readonly catalog_revision?: number;
}

export interface AnalyticalModelLibraryDto {
  readonly revision: number;
  readonly implementation_version: string;
  readonly models: readonly AnalyticalModelManifestDto[];
  readonly user_models: readonly UserAnalyticalModelEntryDto[];
}

export interface AnalyticalModelLibraryUpdateRequestDto
  extends UserAnalyticalModelWriteRequestDto {
  readonly base_revision: number;
}

export interface AnalyticalModelLibraryDeleteRequestDto {
  readonly base_revision: number;
}

export interface AnalyticalModelLibraryDeleteDto {
  readonly revision: number;
}

export interface SimulationContextMetadataDto {
  readonly geometry_kind?: string | null;
  readonly thickness_m?: number | null;
  readonly lateral_size_m?: number | null;
  readonly ms_a_per_m?: number | null;
  readonly aex_j_per_m?: number | null;
  readonly dmi_ind_j_per_m2?: number | null;
  readonly dmi_bulk_j_per_m2?: number | null;
  readonly ku_j_per_m3?: number | null;
  readonly alpha?: number | null;
  readonly external_field_t?: number | null;
  readonly field_polar_angle_deg?: number | null;
  readonly spatially_uniform_ground_state?: boolean | null;
  readonly demag_enabled?: boolean | null;
  readonly exchange_enabled?: boolean | null;
  readonly periodic_in_plane?: boolean | null;
  readonly max_k_rad_per_m?: number | null;
}

export interface SimulationApplicabilityReportDto {
  readonly status: AnalyticalModelApplicabilityStatus;
  readonly reasons: readonly string[];
  readonly checked_assumptions: readonly string[];
}

export interface ScientificModelProvenanceDto {
  readonly model_id: string;
  readonly model_version: string;
  readonly implementation_version: string;
  readonly formulation_id: string;
  readonly enabled_effects: readonly string[];
  readonly effective_parameters_si: Readonly<Record<string, number>>;
  readonly sampling: SamplingSpecDto;
  readonly publications: readonly PublicationCitationDto[];
  readonly implementation_validation_status: AnalyticalModelValidationStatus;
  readonly applicability_status: AnalyticalModelApplicabilityStatus;
  readonly applicability_reasons?: readonly string[];
  readonly input_sha256: string;
}

export interface EvaluateRequestDto {
  readonly formulation_id: string;
  readonly enabled_effects?: readonly string[];
  readonly parameters_si?: Readonly<Record<string, number>>;
  readonly quantity: AnalyticalQuantityKind;
  readonly sampling?: SamplingSpecDto;
  readonly simulation_context?: SimulationContextMetadataDto | null;
}

export interface EvaluatedBranchDto {
  readonly branch_id: string;
  readonly mode_id?: string | null;
  readonly label: string;
  readonly mode_index: number;
  readonly sample_ids?: readonly string[];
  readonly x_si: readonly number[];
  readonly y_si: readonly number[];
}

export interface EvaluatedGrid2DDto {
  readonly branch_id: string;
  readonly mode_id?: string | null;
  readonly label: string;
  readonly mode_index?: number;
  readonly x_sample_ids?: readonly string[];
  readonly y_sample_ids?: readonly string[];
  readonly x_si: readonly number[];
  readonly y_si: readonly number[];
  readonly z_si: readonly number[];
}

export type EvaluatedQuantityPayloadDto =
  | {
      readonly kind: "scalar";
      readonly branch_id?: string;
      readonly mode_id?: string | null;
      readonly sample_id?: string;
      readonly value_si: number;
      readonly unit_si: string;
      readonly label: string;
    }
  | {
      readonly kind: "curve1_d";
      readonly x_label: string;
      readonly x_unit_si: string;
      readonly y_label: string;
      readonly y_unit_si: string;
      readonly branches: readonly EvaluatedBranchDto[];
    }
  | {
      readonly kind: "surface2_d";
      readonly x_label: string;
      readonly x_unit_si: string;
      readonly y_label: string;
      readonly y_unit_si: string;
      readonly z_label: string;
      readonly z_unit_si: string;
      readonly grids: readonly EvaluatedGrid2DDto[];
    };

export interface EvaluateResultDto {
  readonly quantity: AnalyticalQuantityKind;
  readonly payload: EvaluatedQuantityPayloadDto;
  readonly provenance: ScientificModelProvenanceDto;
  readonly warnings?: readonly string[];
}

export type FitParameterSpecDto =
  | { readonly mode: "fixed"; readonly value_si: number }
  | {
      readonly mode: "fit";
      readonly initial_si: number;
      readonly lower_bound_si?: number | null;
      readonly upper_bound_si?: number | null;
    };

export interface FitRequestDto {
  readonly formulation_id: string;
  readonly enabled_effects?: readonly string[];
  readonly quantity: AnalyticalQuantityKind;
  readonly parameters: Readonly<Record<string, FitParameterSpecDto>>;
  readonly x_si: readonly number[];
  readonly y_si: readonly number[];
  readonly branch_id?: string | null;
  readonly mode_id?: string | null;
  readonly sample_ids?: readonly string[];
  readonly sampling_hints?: SamplingSpecDto;
  readonly max_iterations?: number;
  readonly simulation_context?: SimulationContextMetadataDto | null;
}

export interface FitResultDto {
  readonly quantity: AnalyticalQuantityKind;
  readonly branch_id: string;
  readonly mode_id?: string | null;
  readonly sample_ids?: readonly string[];
  readonly fitted_parameters_si: Readonly<Record<string, number>>;
  readonly parameter_uncertainties_si: Readonly<Record<string, number>>;
  readonly rmse_si: number;
  readonly max_abs_error_si: number;
  readonly r_squared: number;
  readonly iterations: number;
  readonly converged: boolean;
  readonly x_si: readonly number[];
  readonly fitted_y_si: readonly number[];
  readonly residuals_si: readonly number[];
  readonly provenance: ScientificModelProvenanceDto;
}

export interface ValidateRequestDto {
  readonly formulation_id: string;
  readonly enabled_effects?: readonly string[];
  readonly parameters_si?: Readonly<Record<string, number>>;
  readonly quantity: AnalyticalQuantityKind;
  readonly x_si: readonly number[];
  readonly y_si: readonly number[];
  readonly branch_id?: string | null;
  readonly mode_id?: string | null;
  readonly sample_ids?: readonly string[];
  readonly sampling_hints?: SamplingSpecDto;
  readonly domain_min_si?: number | null;
  readonly domain_max_si?: number | null;
  readonly tolerance_rel?: number;
  readonly simulation_context?: SimulationContextMetadataDto | null;
}

export interface ValidateResultDto {
  readonly quantity: AnalyticalQuantityKind;
  readonly branch_id: string;
  readonly mode_id?: string | null;
  readonly sample_ids?: readonly string[];
  readonly sample_count: number;
  readonly rmse_si: number;
  readonly max_abs_error_si: number;
  readonly mean_relative_error: number;
  readonly max_relative_error: number;
  readonly tolerance_rel: number;
  readonly within_tolerance: boolean;
  readonly x_si: readonly number[];
  readonly simulation_y_si: readonly number[];
  readonly model_y_si: readonly number[];
  readonly residuals_si: readonly number[];
  readonly applicability: SimulationApplicabilityReportDto;
  readonly provenance: ScientificModelProvenanceDto;
}

// ============================================================================
// 2. MANIFEST-DRIVEN DRAFT, VALIDATION & COMPOSITION LOGIC (ZERO MODEL BRANCHES)
// ============================================================================

export interface AnalyticalStudyDraft {
  readonly modelId: string;
  readonly modelVersion: string;
  readonly formulationId: string;
  readonly enabledEffects: readonly string[];
  readonly parametersSi: Readonly<Record<string, number>>;
  readonly quantity: AnalyticalQuantityKind;
  readonly sampling: SamplingSpecDto;
  readonly presetId: string | null;
  readonly fitParameterModes: Readonly<Record<string, FitParameterMode>>;
}

export interface CompositionValidationResult {
  readonly valid: boolean;
  readonly errors: readonly string[];
}

export interface ParameterValidationError {
  readonly parameterId: string;
  readonly message: string;
}

export interface AnalyticalParameterImportSource {
  readonly sourceId: string;
  readonly sourceKind: "ferromagnet" | "region";
  readonly sourceLabel: string;
  readonly parametersSi: Readonly<Record<string, number | null | undefined>>;
}

export interface AnalyticalParameterImportDiffItem {
  readonly parameterId: string;
  readonly symbol: string;
  readonly label: string;
  readonly siUnit: string;
  readonly displayUnit: string;
  readonly displayScale: number;
  readonly currentSi: number | null;
  readonly importedSi: number | null;
  readonly status: "changed" | "unchanged" | "missing_in_source";
}

export interface AnalyticalParameterImportPreview {
  readonly sourceId: string;
  readonly sourceKind: "ferromagnet" | "region";
  readonly sourceLabel: string;
  readonly items: readonly AnalyticalParameterImportDiffItem[];
  readonly changedCount: number;
  readonly missingCount: number;
}

export type AnalyticalFitWeightingMode = "uniform" | "inverse_y_squared";

export interface AnalyticalTabularColumnSpec {
  readonly name: string;
  readonly values: readonly number[];
}

export interface ParsedTabularDataset {
  readonly columns: readonly AnalyticalTabularColumnSpec[];
  readonly rowCount: number;
  readonly sampleIds: readonly string[];
  readonly errors: readonly string[];
}

export interface AnalyticalFitDataMapping {
  readonly xColumn: string;
  readonly yColumn: string;
  readonly xUnitToSiFactor: number;
  readonly yUnitToSiFactor: number;
  readonly xMinSi?: number | null;
  readonly xMaxSi?: number | null;
  readonly weighting: AnalyticalFitWeightingMode;
  readonly branchId?: string | null;
  readonly modeId?: string | null;
  readonly maxIterations?: number;
}

export interface ProjectAnalyticalModelSnapshot {
  readonly schemaVersion: "fullmag.analytical-model-project-copy.v1";
  readonly modelInstanceId: string;
  readonly label: string;
  readonly savedAtIso: string;
  readonly manifestSnapshot: AnalyticalModelManifestDto;
  readonly draft: AnalyticalStudyDraft;
  readonly committedResult: EvaluateResultDto | null;
}

export const ANALYTICAL_UNIT_SCALES: Readonly<Record<string, { readonly label: string; readonly toSiFactor: number; readonly siUnit: string }>> = {
  Hz: { label: "Hz", toSiFactor: 1, siUnit: "Hz" },
  MHz: { label: "MHz", toSiFactor: 1e6, siUnit: "Hz" },
  GHz: { label: "GHz", toSiFactor: 1e9, siUnit: "Hz" },
  T: { label: "T", toSiFactor: 1, siUnit: "T" },
  mT: { label: "mT", toSiFactor: 1e-3, siUnit: "T" },
  Oe: { label: "Oe", toSiFactor: 1e-4, siUnit: "T" },
  "rad/m": { label: "rad/m", toSiFactor: 1, siUnit: "rad/m" },
  "rad/um": { label: "rad/µm", toSiFactor: 1e6, siUnit: "rad/m" },
  "rad/nm": { label: "rad/nm", toSiFactor: 1e9, siUnit: "rad/m" },
  m: { label: "m", toSiFactor: 1, siUnit: "m" },
  um: { label: "µm", toSiFactor: 1e-6, siUnit: "m" },
  nm: { label: "nm", toSiFactor: 1e-9, siUnit: "m" },
  "m/s": { label: "m/s", toSiFactor: 1, siUnit: "m/s" },
  "km/s": { label: "km/s", toSiFactor: 1e3, siUnit: "m/s" },
  "1": { label: "dimensionless", toSiFactor: 1, siUnit: "1" },
};

export function unitsForSiUnit(
  siUnit: string | null | undefined,
): readonly { readonly key: string; readonly label: string; readonly toSiFactor: number }[] {
  const normalized = (siUnit ?? "").trim();
  const matched = Object.entries(ANALYTICAL_UNIT_SCALES)
    .filter(([, meta]) => meta.siUnit === normalized)
    .map(([key, meta]) => ({
      key,
      label: meta.label,
      toSiFactor: meta.toSiFactor,
    }));
  if (matched.length > 0) return matched;
  return [{ key: normalized || "1", label: normalized || "1", toSiFactor: 1 }];
}

export function toAnalyticalModelCatalogSummary(
  manifest: AnalyticalModelManifestDto,
): AnalyticalModelCatalogSummary {
  return {
    modelId: manifest.model_id,
    modelVersion: manifest.model_version,
    title: manifest.title,
    category: manifest.category,
    outputQuantities: (manifest.outputs ?? []).map((o) => o.kind),
    supportsEvaluate: manifest.capabilities.evaluate,
    supportsFit: manifest.capabilities.fit,
    supportsValidate: manifest.capabilities.validate,
    supportsParameterSweep: manifest.capabilities.parameter_sweep,
  };
}

export function toScientificModelProvenance(
  wire: ScientificModelProvenanceDto,
  evaluatedAtIso?: string,
): ScientificModelProvenance {
  return {
    modelId: wire.model_id,
    modelVersion: wire.model_version,
    implementationVersion: wire.implementation_version,
    formulationId: wire.formulation_id,
    enabledEffects: [...(wire.enabled_effects ?? [])],
    effectiveParametersSi: { ...(wire.effective_parameters_si ?? {}) },
    samplingSpec: (wire.sampling ?? {}) as Readonly<Record<string, unknown>>,
    publications: (wire.publications ?? []).map((pub) => ({
      authors: pub.authors,
      title: pub.title,
      journal: pub.journal,
      year: pub.year,
      ...(pub.doi ? { doi: pub.doi } : {}),
      ...(pub.equations?.length ? { equations: [...pub.equations] } : {}),
    })),
    implementationValidationStatus: wire.implementation_validation_status,
    applicabilityStatus: wire.applicability_status,
    ...(wire.applicability_reasons?.length
      ? { applicabilityReasons: [...wire.applicability_reasons] }
      : {}),
    ...(evaluatedAtIso ? { evaluatedAtIso } : {}),
  };
}

export function validateManifestComposition(
  manifest: AnalyticalModelManifestDto,
  formulationId: string,
  enabledEffects: readonly string[],
): CompositionValidationResult {
  const errors: string[] = [];
  const formulations = manifest.formulations ?? [];
  const extensions = manifest.extensions ?? [];
  const forbiddenCombinations = manifest.forbidden_combinations ?? [];
  const formulation = formulations.find((f) => f.id === formulationId);
  if (!formulation) {
    errors.push(`Unknown formulation "${formulationId}" for model "${manifest.model_id}".`);
    return { valid: false, errors };
  }

  const enabledSet = new Set(enabledEffects);
  for (const effectId of enabledSet) {
    const ext = extensions.find((e) => e.id === effectId);
    if (!ext) {
      errors.push(`Unknown physical effect "${effectId}" for model "${manifest.model_id}".`);
      continue;
    }
    const allowed = ext.allowed_formulations ?? [];
    if (allowed.length > 0 && !allowed.includes(formulationId)) {
      errors.push(
        `Physical effect "${ext.label}" is not supported by formulation "${formulation.label}" (requires: ${allowed.join(", ")}).`,
      );
    }
  }

  for (const rule of forbiddenCombinations) {
    if (rule.formulation_id && rule.formulation_id !== formulationId) {
      continue;
    }
    if (
      (rule.conflicting_effects ?? []).length > 0 &&
      rule.conflicting_effects.every((eff) => enabledSet.has(eff))
    ) {
      errors.push(rule.reason);
    }
  }

  return {
    valid: errors.length === 0,
    errors,
  };
}

export function resolveVisibleParameters(
  manifest: AnalyticalModelManifestDto,
  enabledEffects: readonly string[],
): readonly ParameterDescriptorDto[] {
  const enabledSet = new Set(enabledEffects);
  return (manifest.parameters ?? []).filter((param) => {
    const gate = param.visible_when_effects ?? [];
    if (gate.length === 0) return true;
    return gate.some((eff) => enabledSet.has(eff));
  });
}

export function groupParametersByGroup(
  parameters: readonly ParameterDescriptorDto[],
): readonly { readonly group: string; readonly parameters: readonly ParameterDescriptorDto[] }[] {
  const order: string[] = [];
  const buckets = new Map<string, ParameterDescriptorDto[]>();
  for (const param of parameters) {
    const key = param.group || "general";
    if (!buckets.has(key)) {
      order.push(key);
      buckets.set(key, []);
    }
    buckets.get(key)!.push(param);
  }
  return order.map((group) => ({ group, parameters: buckets.get(group)! }));
}

export function validateManifestParameters(
  manifest: AnalyticalModelManifestDto,
  parametersSi: Readonly<Record<string, number>>,
  enabledEffects: readonly string[],
): readonly ParameterValidationError[] {
  const visible = resolveVisibleParameters(manifest, enabledEffects);
  const errors: ParameterValidationError[] = [];

  for (const param of visible) {
    const value = parametersSi[param.id] ?? param.default_value_si;
    if (!Number.isFinite(value)) {
      errors.push({
        parameterId: param.id,
        message: `${param.label} (${param.symbol}) must be a finite number.`,
      });
      continue;
    }
    if (param.min_si != null && value < param.min_si) {
      errors.push({
        parameterId: param.id,
        message: `${param.label} must be ≥ ${param.min_si} ${param.si_unit}.`,
      });
    }
    if (param.max_si != null && value > param.max_si) {
      errors.push({
        parameterId: param.id,
        message: `${param.label} must be ≤ ${param.max_si} ${param.si_unit}.`,
      });
    }
  }
  return errors;
}

/**
 * Purely quantity-dimensionality & SI-unit driven default sampling builder.
 * ZERO model-name or publication-name branches.
 */
export function buildDefaultSamplingForQuantity(
  manifest: AnalyticalModelManifestDto,
  quantityKind: AnalyticalQuantityKind,
  preset?: PublicationPresetDto | null,
): SamplingSpecDto {
  if (preset && preset.default_quantity === quantityKind && preset.default_sampling) {
    return {
      ...preset.default_sampling,
      ...(preset.default_sampling.axis_x ? { axis_x: { ...preset.default_sampling.axis_x } } : {}),
      ...(preset.default_sampling.axis_y ? { axis_y: { ...preset.default_sampling.axis_y } } : {}),
    };
  }
  const descriptor = manifest.outputs.find((o) => o.kind === quantityKind);
  if (!descriptor || descriptor.dimensionality === 0) {
    return {};
  }

  const defaultBoundsForUnit = (unitSi: string | null | undefined, signed: boolean): AxisSamplingSpecDto => {
    switch (unitSi) {
      case "T":
        return { min: 0.01, max: 0.5, samples: 121 };
      case "rad/m":
        return signed
          ? { min: -20e6, max: 20e6, samples: 41 }
          : { min: 0, max: 25e6, samples: 121 };
      case "Hz":
        return { min: 1e9, max: 30e9, samples: 121 };
      case "s":
        return { min: 0, max: 5e-9, samples: 121 };
      default:
        return { min: 0, max: 1, samples: 81 };
    }
  };

  if (descriptor.dimensionality === 1) {
    return {
      axis_x: defaultBoundsForUnit(descriptor.x_unit_si, false),
    };
  }
  return {
    axis_x: defaultBoundsForUnit(descriptor.x_unit_si, true),
    axis_y: defaultBoundsForUnit(descriptor.y_unit_si, true),
  };
}

export function createDefaultAnalyticalStudyDraft(
  manifest: AnalyticalModelManifestDto,
  presetId?: string | null,
): AnalyticalStudyDraft {
  const presets = manifest.presets ?? [];
  const formulations = manifest.formulations ?? [];
  const extensions = manifest.extensions ?? [];
  const parameters = manifest.parameters ?? [];
  const outputs = manifest.outputs ?? [];

  const chosenPreset =
    (presetId ? presets.find((p) => p.preset_id === presetId) : null) ??
    presets[0] ??
    null;

  const defaultFormulation =
    chosenPreset?.formulation_id ??
    formulations.find((f) => f.is_default)?.id ??
    formulations[0]?.id ??
    "default";

  const defaultEffects = chosenPreset
    ? [...(chosenPreset.enabled_effects ?? [])]
    : extensions.filter((e) => e.default_enabled).map((e) => e.id);

  const parametersSi: Record<string, number> = {};
  for (const param of parameters) {
    parametersSi[param.id] =
      chosenPreset?.parameters_si?.[param.id] ?? param.default_value_si;
  }

  const quantity: AnalyticalQuantityKind =
    chosenPreset?.default_quantity ?? outputs[0]?.kind ?? "f0_scalar";

  const fitParameterModes: Record<string, FitParameterMode> = {};
  for (const param of parameters) {
    fitParameterModes[param.id] = {
      mode: "fixed",
      value: parametersSi[param.id] ?? param.default_value_si,
    };
  }

  return {
    modelId: manifest.model_id,
    modelVersion: manifest.model_version,
    formulationId: defaultFormulation,
    enabledEffects: defaultEffects,
    parametersSi,
    quantity,
    sampling: buildDefaultSamplingForQuantity(manifest, quantity, chosenPreset),
    presetId: chosenPreset?.preset_id ?? null,
    fitParameterModes,
  };
}

export function applyPresetToAnalyticalStudyDraft(
  manifest: AnalyticalModelManifestDto,
  presetId: string,
  currentDraft?: AnalyticalStudyDraft | null,
): AnalyticalStudyDraft {
  const preset = manifest.presets.find((p) => p.preset_id === presetId);
  if (!preset) {
    return currentDraft ?? createDefaultAnalyticalStudyDraft(manifest);
  }
  return createDefaultAnalyticalStudyDraft(manifest, preset.preset_id);
}

export function buildEvaluateRequest(
  draft: AnalyticalStudyDraft,
  simulationContext?: SimulationContextMetadataDto | null,
): EvaluateRequestDto {
  return {
    formulation_id: draft.formulationId,
    enabled_effects: [...draft.enabledEffects],
    parameters_si: { ...draft.parametersSi },
    quantity: draft.quantity,
    sampling: { ...draft.sampling },
    ...(simulationContext ? { simulation_context: simulationContext } : {}),
  };
}

export function buildFitRequest(
  draft: AnalyticalStudyDraft,
  dataset: ParsedTabularDataset,
  mapping: AnalyticalFitDataMapping,
  simulationContext?: SimulationContextMetadataDto | null,
): { readonly request: FitRequestDto | null; readonly errors: readonly string[] } {
  const errors: string[] = [];
  const xCol = dataset.columns.find((c) => c.name === mapping.xColumn);
  const yCol = dataset.columns.find((c) => c.name === mapping.yColumn);
  if (!xCol) errors.push(`X column "${mapping.xColumn}" was not found.`);
  if (!yCol) errors.push(`Y column "${mapping.yColumn}" was not found.`);
  if (!Number.isFinite(mapping.xUnitToSiFactor) || mapping.xUnitToSiFactor <= 0) {
    errors.push("X unit scale factor must be a positive finite number.");
  }
  if (!Number.isFinite(mapping.yUnitToSiFactor) || mapping.yUnitToSiFactor <= 0) {
    errors.push("Y unit scale factor must be a positive finite number.");
  }

  const parameters: Record<string, FitParameterSpecDto> = {};
  let freeParamCount = 0;
  for (const [paramId, modeSpec] of Object.entries(draft.fitParameterModes)) {
    if (modeSpec.mode === "fit") {
      freeParamCount += 1;
      parameters[paramId] = {
        mode: "fit",
        initial_si: modeSpec.initial,
        ...(modeSpec.lowerBound !== undefined ? { lower_bound_si: modeSpec.lowerBound } : {}),
        ...(modeSpec.upperBound !== undefined ? { upper_bound_si: modeSpec.upperBound } : {}),
      };
    } else {
      parameters[paramId] = {
        mode: "fixed",
        value_si: draft.parametersSi[paramId] ?? modeSpec.value,
      };
    }
  }
  for (const [paramId, val] of Object.entries(draft.parametersSi)) {
    if (!parameters[paramId]) {
      parameters[paramId] = { mode: "fixed", value_si: val };
    }
  }
  if (freeParamCount === 0) {
    errors.push("Select at least one free parameter to fit.");
  }

  if (errors.length > 0 || !xCol || !yCol) {
    return { request: null, errors };
  }

  const xSi: number[] = [];
  const ySi: number[] = [];
  const sampleIds: string[] = [];
  const n = Math.min(xCol.values.length, yCol.values.length);
  for (let i = 0; i < n; i += 1) {
    const xv = xCol.values[i]! * mapping.xUnitToSiFactor;
    const yv = yCol.values[i]! * mapping.yUnitToSiFactor;
    if (!Number.isFinite(xv) || !Number.isFinite(yv)) continue;
    if (mapping.xMinSi != null && xv < mapping.xMinSi) continue;
    if (mapping.xMaxSi != null && xv > mapping.xMaxSi) continue;
    xSi.push(xv);
    ySi.push(yv);
    sampleIds.push(dataset.sampleIds[i] ?? `row:${i}`);
  }

  if (xSi.length < Math.max(2, freeParamCount)) {
    return {
      request: null,
      errors: [
        `Fit requires at least ${Math.max(2, freeParamCount)} finite points within the selected range (found ${xSi.length}).`,
      ],
    };
  }

  return {
    request: {
      formulation_id: draft.formulationId,
      enabled_effects: [...draft.enabledEffects],
      quantity: draft.quantity,
      parameters,
      x_si: xSi,
      y_si: ySi,
      ...(mapping.branchId ? { branch_id: mapping.branchId } : {}),
      ...(mapping.modeId ? { mode_id: mapping.modeId } : {}),
      sample_ids: sampleIds,
      sampling_hints: { ...draft.sampling },
      max_iterations: mapping.maxIterations ?? 80,
      ...(simulationContext ? { simulation_context: simulationContext } : {}),
    },
    errors: [],
  };
}

export function buildValidateRequest(
  draft: AnalyticalStudyDraft,
  xSi: readonly number[],
  ySi: readonly number[],
  options: {
    readonly sampleIds?: readonly string[];
    readonly branchId?: string | null;
    readonly modeId?: string | null;
    readonly domainMinSi?: number | null;
    readonly domainMaxSi?: number | null;
    readonly toleranceRel?: number;
    readonly simulationContext?: SimulationContextMetadataDto | null;
  } = {},
): ValidateRequestDto {
  return {
    formulation_id: draft.formulationId,
    enabled_effects: [...draft.enabledEffects],
    parameters_si: { ...draft.parametersSi },
    quantity: draft.quantity,
    x_si: [...xSi],
    y_si: [...ySi],
    ...(options.branchId ? { branch_id: options.branchId } : {}),
    ...(options.modeId ? { mode_id: options.modeId } : {}),
    ...(options.sampleIds?.length ? { sample_ids: [...options.sampleIds] } : {}),
    sampling_hints: { ...draft.sampling },
    ...(options.domainMinSi != null ? { domain_min_si: options.domainMinSi } : {}),
    ...(options.domainMaxSi != null ? { domain_max_si: options.domainMaxSi } : {}),
    tolerance_rel: options.toleranceRel ?? 0.05,
    ...(options.simulationContext ? { simulation_context: options.simulationContext } : {}),
  };
}

// ============================================================================
// 3. PARAMETER IMPORT DIFF PREVIEW (FERROMAGNET / REGION -> ANALYTICAL MODEL)
// ============================================================================

const SOURCE_PARAMETER_ALIASES: Readonly<Record<string, readonly string[]>> = {
  Ms: ["Ms", "ms", "ms_a_per_m", "M_s"],
  Aex: ["Aex", "A_ex", "aex", "aex_j_per_m"],
  Ku: ["Ku", "K_u", "ku", "ku_j_per_m3", "K_u1"],
  alpha: ["alpha", "damping"],
  gamma_rad_per_s_T: ["gamma_rad_per_s_T", "gamma", "gyromagnetic_ratio"],
  D_ind: ["D_ind", "d_ind", "dmi_ind", "dmi_ind_j_per_m2"],
  D_bulk: ["D_bulk", "d_bulk", "dmi_bulk", "dmi_bulk_j_per_m2"],
  thickness_m: ["thickness_m", "thickness", "d_m", "d"],
  B_ext: ["B_ext", "b_ext", "external_field_t"],
};

export function computeParameterImportDiff(
  manifest: AnalyticalModelManifestDto,
  currentParamsSi: Readonly<Record<string, number>>,
  source: AnalyticalParameterImportSource,
): AnalyticalParameterImportPreview {
  const items: AnalyticalParameterImportDiffItem[] = [];
  let changedCount = 0;
  let missingCount = 0;

  for (const param of manifest.parameters) {
    const aliases = SOURCE_PARAMETER_ALIASES[param.id] ?? [param.id];
    let importedSi: number | null = null;
    for (const key of aliases) {
      const candidate = source.parametersSi[key];
      if (typeof candidate === "number" && Number.isFinite(candidate)) {
        importedSi = candidate;
        break;
      }
    }
    const currentSi = currentParamsSi[param.id] ?? param.default_value_si;
    let status: AnalyticalParameterImportDiffItem["status"];
    if (importedSi === null) {
      status = "missing_in_source";
      missingCount += 1;
    } else if (Math.abs(importedSi - currentSi) <= 1e-12 * Math.max(1, Math.abs(currentSi))) {
      status = "unchanged";
    } else {
      status = "changed";
      changedCount += 1;
    }
    items.push({
      parameterId: param.id,
      symbol: param.symbol,
      label: param.label,
      siUnit: param.si_unit,
      displayUnit: param.display_unit,
      displayScale: param.display_scale,
      currentSi,
      importedSi,
      status,
    });
  }

  return {
    sourceId: source.sourceId,
    sourceKind: source.sourceKind,
    sourceLabel: source.sourceLabel,
    items,
    changedCount,
    missingCount,
  };
}

export function applyParameterImportDiff(
  currentParamsSi: Readonly<Record<string, number>>,
  preview: AnalyticalParameterImportPreview,
  selectedParameterIds?: ReadonlySet<string>,
): Record<string, number> {
  const next: Record<string, number> = { ...currentParamsSi };
  for (const item of preview.items) {
    if (item.importedSi === null) continue;
    if (selectedParameterIds && !selectedParameterIds.has(item.parameterId)) continue;
    next[item.parameterId] = item.importedSi;
  }
  return next;
}

// ============================================================================
// 4. TABULAR DATA PARSER (CSV / TSV / JSON) & SELF-CONTAINED PROJECT COPY
// ============================================================================

export function parseTabularDataForFit(
  rawText: string,
  format: "csv" | "json",
): ParsedTabularDataset {
  const trimmed = rawText.trim();
  if (!trimmed) {
    return { columns: [], rowCount: 0, sampleIds: [], errors: ["Input data is empty."] };
  }

  if (format === "json") {
    try {
      const parsed: unknown = JSON.parse(trimmed);
      if (Array.isArray(parsed)) {
        if (parsed.length === 0) {
          return { columns: [], rowCount: 0, sampleIds: [], errors: ["JSON array is empty."] };
        }
        const first = parsed[0];
        if (first && typeof first === "object" && !Array.isArray(first)) {
          const keys = Object.keys(first as Record<string, unknown>);
          const numericCols: AnalyticalTabularColumnSpec[] = [];
          const sampleIds: string[] = [];
          for (let r = 0; r < parsed.length; r += 1) {
            const rec = parsed[r] as Record<string, unknown>;
            const sid = typeof rec.sample_id === "string" ? rec.sample_id : `json:${r}`;
            sampleIds.push(sid);
          }
          for (const key of keys) {
            if (key === "sample_id") continue;
            const values: number[] = [];
            let hasNumeric = false;
            for (const row of parsed) {
              const rawVal = (row as Record<string, unknown>)[key];
              const num = typeof rawVal === "number" ? rawVal : Number(rawVal);
              if (Number.isFinite(num)) hasNumeric = true;
              values.push(num);
            }
            if (hasNumeric) {
              numericCols.push({ name: key, values });
            }
          }
          return {
            columns: numericCols,
            rowCount: parsed.length,
            sampleIds,
            errors: numericCols.length < 2 ? ["JSON requires at least 2 numeric columns."] : [],
          };
        }
      } else if (parsed && typeof parsed === "object") {
        const obj = parsed as Record<string, unknown>;
        const columns: AnalyticalTabularColumnSpec[] = [];
        let rowCount = 0;
        for (const [key, val] of Object.entries(obj)) {
          if (Array.isArray(val) && val.every((v) => typeof v === "number" && Number.isFinite(v))) {
            columns.push({ name: key, values: val as number[] });
            rowCount = Math.max(rowCount, val.length);
          }
        }
        const explicitIds = Array.isArray(obj.sample_ids)
          ? (obj.sample_ids as unknown[]).map((v, idx) =>
              typeof v === "string" ? v : `json:${idx}`,
            )
          : Array.from({ length: rowCount }, (_, idx) => `json:${idx}`);
        return {
          columns,
          rowCount,
          sampleIds: explicitIds,
          errors: columns.length < 2 ? ["JSON object requires at least 2 numeric column arrays."] : [],
        };
      }
      return {
        columns: [],
        rowCount: 0,
        sampleIds: [],
        errors: ["Unsupported JSON structure; provide an array of row objects or column arrays."],
      };
    } catch (error) {
      return {
        columns: [],
        rowCount: 0,
        sampleIds: [],
        errors: [`Invalid JSON: ${error instanceof Error ? error.message : String(error)}`],
      };
    }
  }

  // CSV / TSV
  const lines = trimmed
    .split(/\r?\n/)
    .map((line) => line.trim())
    .filter((line) => line.length > 0 && !line.startsWith("#"));
  if (lines.length < 2) {
    return {
      columns: [],
      rowCount: 0,
      sampleIds: [],
      errors: ["CSV requires a header row and at least 1 data row."],
    };
  }
  const delimiter = lines[0]!.includes("\t")
    ? "\t"
    : lines[0]!.includes(";")
      ? ";"
      : ",";
  const headers = lines[0]!.split(delimiter).map((h) => h.trim());
  const dataLines = lines.slice(1);
  const colValues: number[][] = headers.map(() => []);
  const sampleIds: string[] = [];
  const sampleIdIdx = headers.findIndex((h) => h.toLowerCase() === "sample_id");

  for (let r = 0; r < dataLines.length; r += 1) {
    const cells = dataLines[r]!.split(delimiter).map((c) => c.trim());
    sampleIds.push(
      sampleIdIdx >= 0 && cells[sampleIdIdx] ? cells[sampleIdIdx]! : `csv:${r}`,
    );
    for (let c = 0; c < headers.length; c += 1) {
      const parsedVal = Number(cells[c] ?? "");
      colValues[c]!.push(parsedVal);
    }
  }

  const columns: AnalyticalTabularColumnSpec[] = [];
  for (let c = 0; c < headers.length; c += 1) {
    if (c === sampleIdIdx) continue;
    const vals = colValues[c]!;
    if (vals.some((v) => Number.isFinite(v))) {
      columns.push({ name: headers[c] || `col_${c}`, values: vals });
    }
  }

  return {
    columns,
    rowCount: dataLines.length,
    sampleIds,
    errors: columns.length < 2 ? ["CSV requires at least 2 numeric columns."] : [],
  };
}

export function serializeProjectAnalyticalModel(
  manifest: AnalyticalModelManifestDto,
  draft: AnalyticalStudyDraft,
  committedResult: EvaluateResultDto | null,
  modelInstanceId: string,
  label: string,
  savedAtIso?: string,
): ProjectAnalyticalModelSnapshot {
  return {
    schemaVersion: "fullmag.analytical-model-project-copy.v1",
    modelInstanceId,
    label,
    savedAtIso: savedAtIso ?? new Date().toISOString(),
    manifestSnapshot: JSON.parse(JSON.stringify(manifest)) as AnalyticalModelManifestDto,
    draft: JSON.parse(JSON.stringify(draft)) as AnalyticalStudyDraft,
    committedResult: committedResult
      ? (JSON.parse(JSON.stringify(committedResult)) as EvaluateResultDto)
      : null,
  };
}

export function deserializeProjectAnalyticalModel(
  raw: unknown,
): ProjectAnalyticalModelSnapshot | null {
  if (!raw || typeof raw !== "object") return null;
  const rec = raw as Record<string, unknown>;
  if (rec.schemaVersion !== "fullmag.analytical-model-project-copy.v1") return null;
  if (
    typeof rec.modelInstanceId !== "string" ||
    typeof rec.label !== "string" ||
    !rec.manifestSnapshot ||
    !rec.draft
  ) {
    return null;
  }
  return rec as unknown as ProjectAnalyticalModelSnapshot;
}

// ============================================================================
// 5. REPRODUCIBLE PYTHON SCRIPT GENERATOR (ZERO MODEL-SPECIFIC BRANCHES)
// ============================================================================

export function generateAnalyticalStudyPythonScript(
  manifest: AnalyticalModelManifestDto,
  draft: AnalyticalStudyDraft,
): string {
  const paramLines = Object.entries(draft.parametersSi)
    .sort(([a], [b]) => a.localeCompare(b))
    .map(([k, v]) => `    ${JSON.stringify(k)}: ${Number.isFinite(v) ? v : 0},`)
    .join("\n");

  const samplingJson = JSON.stringify(draft.sampling, null, 4)
    .replace(/\btrue\b/g, "True")
    .replace(/\bfalse\b/g, "False")
    .replace(/\bnull\b/g, "None");

  const citationComments = (manifest.publications ?? [])
    .map((p) => `# Ref: ${p.authors} (${p.year}), "${p.title}", ${p.journal}${p.doi ? ` [${p.doi}]` : ""}`)
    .join("\n");

  return [
    "import fullmag as fm",
    "",
    `# Analytical Model: ${manifest.title} (${manifest.model_id} v${manifest.model_version})`,
    citationComments,
    "",
    `parameters_si = {\n${paramLines}\n}`,
    "",
    `sampling = ${samplingJson}`,
    "",
    "result = fm.analysis.models.evaluate(",
    `    ${JSON.stringify(draft.modelId)},`,
    `    formulation_id=${JSON.stringify(draft.formulationId)},`,
    `    enabled_effects=${JSON.stringify([...draft.enabledEffects])},`,
    "    parameters_si=parameters_si,",
    `    quantity=${JSON.stringify(draft.quantity)},`,
    "    sampling=sampling,",
    ")",
    'print("Quantity:", result["quantity"])',
    'print("Provenance SHA-256:", result["provenance"]["input_sha256"])',
    'print("Validation status:", result["provenance"]["implementation_validation_status"])',
    'print("Applicability status:", result["provenance"]["applicability_status"])',
  ].join("\n");
}

// ============================================================================
// 6. Z-SORTED CANVAS2D 3D SURFACE PROJECTOR FOR ANY `surface2_d` (0 WEBGL!)
// ============================================================================

export interface AnalyticalSurface3DCamera {
  readonly azimuthDeg: number;
  readonly elevationDeg: number;
  readonly zoom: number;
}

export interface ProjectedAnalyticalQuad {
  readonly points: readonly [
    readonly [number, number],
    readonly [number, number],
    readonly [number, number],
    readonly [number, number],
  ];
  readonly depth: number;
  readonly normalizedZ: number;
}

export interface ProjectedAnalyticalSurface3D {
  readonly quads: readonly ProjectedAnalyticalQuad[];
  readonly zMin: number;
  readonly zMax: number;
  readonly xMin: number;
  readonly xMax: number;
  readonly yMin: number;
  readonly yMax: number;
  readonly strideX: number;
  readonly strideY: number;
}

export function buildAnalyticalSurface3DScene(
  grid: EvaluatedGrid2DDto,
  width: number,
  height: number,
  camera: AnalyticalSurface3DCamera,
  maxMeshCellsPerAxis = 36,
): ProjectedAnalyticalSurface3D {
  const nx = grid.x_si.length;
  const ny = grid.y_si.length;
  if (nx < 2 || ny < 2 || grid.z_si.length < nx * ny) {
    return {
      quads: [],
      zMin: 0,
      zMax: 1,
      xMin: 0,
      xMax: 1,
      yMin: 0,
      yMax: 1,
      strideX: 1,
      strideY: 1,
    };
  }

  const xExtrema = minMaxFinite(grid.x_si) ?? { min: 0, max: 1 };
  const yExtrema = minMaxFinite(grid.y_si) ?? { min: 0, max: 1 };
  const zExtrema = minMaxFinite(grid.z_si) ?? { min: 0, max: 1 };

  const xSpan = Math.max(1e-30, xExtrema.max - xExtrema.min);
  const ySpan = Math.max(1e-30, yExtrema.max - yExtrema.min);
  const zSpan = Math.max(1e-30, zExtrema.max - zExtrema.min);

  const strideX = Math.max(1, Math.ceil((nx - 1) / maxMeshCellsPerAxis));
  const strideY = Math.max(1, Math.ceil((ny - 1) / maxMeshCellsPerAxis));

  const az = (camera.azimuthDeg * Math.PI) / 180;
  const el = (camera.elevationDeg * Math.PI) / 180;
  const cosAz = Math.cos(az);
  const sinAz = Math.sin(az);
  const cosEl = Math.cos(el);
  const sinEl = Math.sin(el);
  const scale = Math.min(width, height) * 0.36 * Math.max(0.4, Math.min(3.0, camera.zoom));
  const cx = width * 0.5;
  const cy = height * 0.54;

  const project = (ix: number, iy: number): { x: number; y: number; depth: number; nz: number } => {
    const u = ((grid.x_si[ix]! - xExtrema.min) / xSpan) * 2 - 1;
    const v = ((grid.y_si[iy]! - yExtrema.min) / ySpan) * 2 - 1;
    const rawZ = grid.z_si[iy * nx + ix]!;
    const nz = Number.isFinite(rawZ) ? (rawZ - zExtrema.min) / zSpan : 0;
    const w = nz * 1.15 - 0.55;

    const rx = u * cosAz - v * sinAz;
    const ry = u * sinAz + v * cosAz;
    const py = ry * sinEl - w * cosEl;
    const depth = ry * cosEl + w * sinEl;
    return {
      x: cx + rx * scale,
      y: cy + py * scale,
      depth,
      nz,
    };
  };

  const xs: number[] = [];
  for (let ix = 0; ix < nx; ix += strideX) xs.push(ix);
  if (xs[xs.length - 1] !== nx - 1) xs.push(nx - 1);

  const ys: number[] = [];
  for (let iy = 0; iy < ny; iy += strideY) ys.push(iy);
  if (ys[ys.length - 1] !== ny - 1) ys.push(ny - 1);

  const quads: ProjectedAnalyticalQuad[] = [];
  for (let j = 0; j < ys.length - 1; j += 1) {
    const iy0 = ys[j]!;
    const iy1 = ys[j + 1]!;
    for (let i = 0; i < xs.length - 1; i += 1) {
      const ix0 = xs[i]!;
      const ix1 = xs[i + 1]!;
      const p00 = project(ix0, iy0);
      const p10 = project(ix1, iy0);
      const p11 = project(ix1, iy1);
      const p01 = project(ix0, iy1);
      quads.push({
        points: [
          [p00.x, p00.y],
          [p10.x, p10.y],
          [p11.x, p11.y],
          [p01.x, p01.y],
        ],
        depth: (p00.depth + p10.depth + p11.depth + p01.depth) * 0.25,
        normalizedZ: (p00.nz + p10.nz + p11.nz + p01.nz) * 0.25,
      });
    }
  }

  quads.sort((a, b) => a.depth - b.depth);

  return {
    quads,
    zMin: zExtrema.min,
    zMax: zExtrema.max,
    xMin: xExtrema.min,
    xMax: xExtrema.max,
    yMin: yExtrema.min,
    yMax: yExtrema.max,
    strideX,
    strideY,
  };
}

export function buildAnalyticalDerivedDatasetRecipe(
  modelId: string,
  quantity?: AnalyticalQuantityKind,
): DerivedDatasetRecipeRef {
  return {
    kind: "analytical-model",
    analyticalModelId: modelId,
    ...(quantity ? { analyticalQuantity: quantity } : {}),
    spec: {
      path: `analytical://${modelId}`,
      baseline: "raw",
      roi_crop_absorber: false,
      window: "rect",
      zero_pad_factor: 1,
      component: "mz",
      operation: "temporal_fft",
      persist_to_results: false,
    },
  };
}

export function inferQuantityForWorkspaceModel(
  manifest: AnalyticalModelManifestDto,
  model: AnalyticalModelInstance,
): AnalyticalQuantityKind {
  const specQty = model.samplingSpec?.quantity;
  if (
    typeof specQty === "string" &&
    manifest.outputs.some((o) => o.kind === specQty)
  ) {
    return specQty as AnalyticalQuantityKind;
  }
  const preset = model.presetId
    ? manifest.presets.find((p) => p.preset_id === model.presetId)
    : null;
  if (preset && manifest.outputs.some((o) => o.kind === preset.default_quantity)) {
    return preset.default_quantity;
  }
  return manifest.outputs[0]?.kind ?? "f0_scalar";
}

export function buildDraftFromWorkspaceModel(
  manifest: AnalyticalModelManifestDto,
  model: AnalyticalModelInstance,
): AnalyticalStudyDraft {
  const base = createDefaultAnalyticalStudyDraft(manifest, model.presetId);
  const formulationId = manifest.formulations.some((f) => f.id === model.formulationId)
    ? model.formulationId
    : base.formulationId;
  const enabledEffects =
    model.enabledEffects.length > 0 ? [...model.enabledEffects] : [...base.enabledEffects];
  const parametersSi: Record<string, number> = { ...base.parametersSi };
  for (const [key, val] of Object.entries(model.draftParams)) {
    if (typeof val === "number" && Number.isFinite(val)) {
      parametersSi[key] = val;
    }
  }
  const quantity = inferQuantityForWorkspaceModel(manifest, model);
  const rawSampling = model.samplingSpec as Partial<SamplingSpecDto> | undefined;
  const sampling: SamplingSpecDto =
    rawSampling && (rawSampling.axis_x || rawSampling.axis_y || rawSampling.propagation_angle_rad != null)
      ? {
          ...(rawSampling.axis_x ? { axis_x: rawSampling.axis_x } : {}),
          ...(rawSampling.axis_y ? { axis_y: rawSampling.axis_y } : {}),
          ...(rawSampling.propagation_angle_rad != null
            ? { propagation_angle_rad: rawSampling.propagation_angle_rad }
            : {}),
          ...(rawSampling.mode_index != null ? { mode_index: rawSampling.mode_index } : {}),
        }
      : buildDefaultSamplingForQuantity(manifest, quantity);

  return {
    modelId: manifest.model_id,
    modelVersion: manifest.model_version,
    formulationId,
    enabledEffects,
    parametersSi,
    quantity,
    sampling,
    presetId: model.presetId ?? null,
    fitParameterModes:
      Object.keys(model.fitParameterModes).length > 0
        ? { ...base.fitParameterModes, ...model.fitParameterModes }
        : base.fitParameterModes,
  };
}

export function formatValidationStatusLabel(status: AnalyticalModelValidationStatus): string {
  switch (status) {
    case "verified_publication_reproduction":
      return "Verified publication reproduction";
    case "analytical_limit_tested":
      return "Analytical limit tested";
    case "unverified":
      return "Unverified implementation";
  }
}

export function formatApplicabilityStatusLabel(
  status: AnalyticalModelApplicabilityStatus,
): string {
  switch (status) {
    case "compatible":
      return "Compatible";
    case "approximation":
      return "Approximation";
    case "outside_validity_range":
      return "Outside validity range";
    case "incompatible":
      return "Incompatible";
    case "unknown":
      return "Not confirmed";
  }
}
