import type {
  AnalysisDatasetKind,
  AnalysisInstance,
  AnalyticalModelInstance,
  AnalyticalQuantityKind,
  AnalyticalReferenceBinding,
  AnalyzeWorkspaceRuntimeState,
} from "@/kernel/analysis";
import type {
  AnalyticalModelManifestDto,
  EvaluateRequestDto,
  EvaluateResultDto,
  SamplingSpecDto,
} from "@/shared/domain/analysis/analyticalStudyModel";
import {
  extractWireIndexRoi,
  toWireTargetScope,
  type TrajectoryPipelineSpecWithTarget,
  type TrajectoryTargetCatalogWire,
} from "@/shared/domain/analysis/targetScopeModel";
import type {
  TrajectoryBaseline,
  TrajectoryComponent,
  TrajectoryComputeDevice,
  TrajectoryDetrend,
  TrajectoryFftMethod,
  TrajectoryOperation,
  TrajectoryPipelineSpec,
  TrajectoryWindow,
} from "@/shared/domain/analysis/trajectoryPostprocessingApi";

export function extractErrorMessage(error: unknown, fallback: string): string {
  if (error instanceof Error && error.message.trim().length > 0) {
    return error.message;
  }
  if (typeof error === "string" && error.trim().length > 0) {
    return error;
  }
  return fallback;
}

export function isAbortError(error: unknown): boolean {
  return (
    error instanceof DOMException
      ? error.name === "AbortError"
      : error instanceof Error &&
        (error.name === "AbortError" ||
          error.message.toLowerCase().includes("abort"))
  );
}

let inspectorAttemptNonce = 0;

export function nextInspectorAttemptId(prefix: string, id: string): string {
  inspectorAttemptNonce += 1;
  return `${prefix}:${id}:${Date.now().toString(36)}:${inspectorAttemptNonce}`;
}

let refNonce = 0;

function nextReferenceId(prefix: string): string {
  refNonce += 1;
  return `${prefix}-${Date.now().toString(36)}-${refNonce}`;
}

/**
 * Helper builders for `AnalyticalReferenceBinding` kept outside `*Spec.tsx`
 * so canonical Inspector specs never contain bare status discriminants.
 */
export function createLinkedReferenceBinding(
  model: AnalyticalModelInstance,
  quantityKind: AnalyticalQuantityKind,
): AnalyticalReferenceBinding {
  return {
    referenceId: nextReferenceId("ref-link"),
    label: model.label,
    bindingMode: "link",
    quantityKind,
    targetModelInstanceId: model.modelInstanceId,
    presentation: { visible: true, lineStyle: "dashed" },
    status: model.status === "ready" ? "ready" : "draft",
    applicabilityStatus: "unknown",
    applicabilityReasons: [],
    evaluatedRevision: model.computeRevision,
  };
}

export function createCopiedReferenceBinding(
  model: AnalyticalModelInstance,
  quantityKind: AnalyticalQuantityKind,
): AnalyticalReferenceBinding {
  return {
    referenceId: nextReferenceId("ref-copy"),
    label: `${model.label} (Copy)`,
    bindingMode: "copy",
    quantityKind,
    copiedConfig: {
      modelId: model.modelId,
      modelVersion: model.modelVersion,
      formulationId: model.formulationId,
      enabledEffects: [...model.enabledEffects],
      parametersSi: { ...model.draftParams },
      label: `${model.label} (Copy)`,
    },
    presentation: { visible: true, lineStyle: "dotted" },
    status: "draft",
    applicabilityStatus: "unknown",
    applicabilityReasons: [],
    evaluatedRevision: 0,
  };
}

export function createPinnedReferenceBinding(
  model: AnalyticalModelInstance,
  quantityKind: AnalyticalQuantityKind,
  result: EvaluateResultDto,
): AnalyticalReferenceBinding {
  const provenance = result.provenance;
  const pinnedAtIso = new Date().toISOString();
  const payload = result.payload;
  const firstBranch =
    payload.kind === "curve1_d" ? payload.branches[0] : undefined;
  const firstGrid =
    payload.kind === "surface2_d" ? payload.grids[0] : undefined;

  return {
    referenceId: nextReferenceId("ref-pin"),
    label: `${model.label} (Pinned)`,
    bindingMode: "pin",
    quantityKind,
    branchId:
      payload.kind === "scalar"
        ? payload.branch_id
        : (firstBranch?.branch_id ?? firstGrid?.branch_id),
    modeId:
      payload.kind === "scalar"
        ? (payload.mode_id ?? undefined)
        : (firstBranch?.mode_id ?? firstGrid?.mode_id ?? undefined),
    pinnedSnapshot: {
      pinnedAtIso,
      quantityKind,
      branchId:
        payload.kind === "scalar"
          ? payload.branch_id
          : (firstBranch?.branch_id ?? firstGrid?.branch_id),
      modeId:
        payload.kind === "scalar"
          ? (payload.mode_id ?? undefined)
          : (firstBranch?.mode_id ?? firstGrid?.mode_id ?? undefined),
      provenance: {
        modelId: provenance.model_id,
        modelVersion: provenance.model_version,
        implementationVersion: provenance.implementation_version,
        formulationId: provenance.formulation_id,
        enabledEffects: [...(provenance.enabled_effects ?? [])],
        effectiveParametersSi: { ...(provenance.effective_parameters_si ?? {}) },
        samplingSpec: { ...((provenance.sampling ?? {}) as unknown as Record<string, unknown>) },
        publications: (provenance.publications ?? []).map((pub) => ({
          authors: pub.authors,
          title: pub.title,
          journal: pub.journal,
          year: pub.year,
          ...(pub.doi ? { doi: pub.doi } : {}),
          ...(pub.equations ? { equations: [...pub.equations] } : {}),
        })),
        implementationValidationStatus: provenance.implementation_validation_status,
        applicabilityStatus: provenance.applicability_status,
        ...(provenance.applicability_reasons
          ? { applicabilityReasons: [...provenance.applicability_reasons] }
          : {}),
        evaluatedAtIso: pinnedAtIso,
      },
      evaluatedData: {
        quantity: result.quantity,
        payload,
      },
    },
    presentation: { visible: true, lineStyle: "solid" },
    status: "ready",
    applicabilityStatus: provenance.applicability_status,
    applicabilityReasons: [...(provenance.applicability_reasons ?? [])],
    evaluatedRevision: model.computeRevision,
  };
}

export function buildPythonSnippetForInstance(instance: AnalysisInstance): string {
  // Decode JSON as data so nested booleans and nulls work in Python and
  // literal text (including quotes and line breaks in labels) stays intact.
  const value = (data: unknown) => `json.loads(${JSON.stringify(JSON.stringify(data))})`;
  return [
    "# Fullmag Analyze Studio — editable draft configuration",
    "import json",
    "",
    `label = ${JSON.stringify(instance.label)}`,
    `module_id = ${JSON.stringify(instance.moduleId)}`,
    `instance_id = ${JSON.stringify(instance.instanceId)}`,
    `source_id = ${value(instance.sourceId)}`,
    `source_revision = ${value(instance.sourceRevision)}`,
    `input_bindings = ${value(instance.inputBindings)}`,
    `target_scope = ${value(instance.targetScope)}`,
    `params = ${value(instance.draftParams)}`,
  ].join("\n");
}

export function resolveOperationForInstance(
  instance: AnalysisInstance,
): TrajectoryOperation {
  if (instance.moduleId === "analysis.space-time-fft") {
    return (instance.draftParams.methodId ?? instance.draftParams.operation) === "dispersion_3d"
      ? "dispersion_3d" : "dispersion_1d";
  }
  const rawOp = instance.draftParams.operation;
  if (
    rawOp === "temporal_fft" ||
    rawOp === "dispersion_1d" ||
    rawOp === "dispersion_3d" ||
    rawOp === "stft" ||
    rawOp === "core_tracking"
  ) {
    return rawOp;
  }
  switch (instance.moduleId) {
    case "analysis.stft":
      return "stft";
    case "analysis.core-tracking":
    case "analysis.topological-charge":
    case "analysis.magnetic-textures":
      return "core_tracking";
    default:
      return "temporal_fft";
  }
}

export function resolveTrajectoryPathForInstance(
  instance: AnalysisInstance,
  state: AnalyzeWorkspaceRuntimeState,
): string | null {
  if (typeof instance.draftParams.trajectoryPath === "string" && instance.draftParams.trajectoryPath.trim()) {
    return instance.draftParams.trajectoryPath.trim();
  }
  const sourceId = instance.sourceId;
  if (!sourceId) return null;
  const inspection = state.sourceInspections[sourceId];
  if (inspection?.trajectoryPath && inspection.trajectoryPath.trim()) {
    return inspection.trajectoryPath.trim();
  }
  const source = state.sources.find((s) => s.id === sourceId);
  if (source?.kind === "standalone-file" && source.path.trim()) {
    return source.path.trim();
  }
  const datasetPath = inspection?.datasets?.find(
    (d) =>
      d.kind === "time_trajectory" &&
      typeof d.provenance?.path === "string" &&
      d.provenance.path.trim().length > 0,
  )?.provenance?.path;
  if (typeof datasetPath === "string" && datasetPath.trim()) {
    return datasetPath.trim();
  }
  if (source?.kind === "folder-batch" && source.memberPaths[0]?.trim()) {
    return source.memberPaths[0].trim();
  }
  return null;
}

function asTrajectoryBaseline(val: unknown): TrajectoryBaseline {
  if (
    val === "initial" ||
    val === "mean" ||
    val === "raw" ||
    val === "initial_and_mean" ||
    val === "reference_m0"
  ) {
    return val;
  }
  return "mean";
}

function asTrajectoryWindow(val: unknown): TrajectoryWindow {
  if (
    val === "hann" ||
    val === "hamming" ||
    val === "blackman_harris" ||
    val === "kaiser" ||
    val === "tukey" ||
    val === "flattop" ||
    val === "rect"
  ) {
    return val;
  }
  return "hann";
}

function asTrajectoryComponent(val: unknown): TrajectoryComponent {
  if (
    val === "mx" ||
    val === "my" ||
    val === "mz" ||
    val === "transverse" ||
    val === "all" ||
    val === "mx_my" ||
    val === "mx_mz" ||
    val === "my_mz"
  ) {
    return val;
  }
  return "mz";
}

function asZeroPadFactor(val: unknown): 1 | 2 | 4 | 8 {
  if (val === 1 || val === 2 || val === 4 || val === 8) return val;
  return 2;
}

function asDetrend(val: unknown): TrajectoryDetrend {
  if (val === "none" || val === "mean" || val === "linear") return val;
  return "none";
}

function asFftMethod(val: unknown): TrajectoryFftMethod {
  if (val === "coherent_mean" || val === "incoherent_power") return val;
  return "coherent_mean";
}

function asComputeDevice(val: unknown): TrajectoryComputeDevice {
  if (val === "auto" || val === "gpu" || val === "cpu") return val;
  return "auto";
}

export function buildTrajectoryPipelineSpecForInstance(
  instance: AnalysisInstance,
  trajectoryPath: string,
  catalog: TrajectoryTargetCatalogWire | null | undefined,
  axisOrder?: string | null,
  selectedArray?: string | null,
): TrajectoryPipelineSpecWithTarget {
  const params = instance.draftParams;
  const operation = resolveOperationForInstance(instance);
  const wireTarget = toWireTargetScope(instance.targetScope, catalog);
  const indexRoi = extractWireIndexRoi(instance.targetScope, catalog, axisOrder);
  return {
    path: trajectoryPath,
    array_name: typeof params.arrayName === "string" && params.arrayName.trim() ? params.arrayName : selectedArray ?? null,
    t_start_s: typeof params.tStartS === "number" ? params.tStartS : null,
    t_end_s: typeof params.tEndS === "number" ? params.tEndS : null,
    frame_start: typeof params.frameStart === "number" ? params.frameStart : null,
    frame_end: typeof params.frameEnd === "number" ? params.frameEnd : null,
    baseline: asTrajectoryBaseline(params.baseline),
    detrend: asDetrend(params.detrend),
    roi_crop_absorber: false,
    roi_box: indexRoi.roi_box,
    z_range: indexRoi.z_range,
    window: asTrajectoryWindow(params.window),
    ...(operation === "stft" ? {
      stft_window_samples: typeof params.stftWindowSamples === "number" ? params.stftWindowSamples : null,
      stft_hop_samples: typeof params.stftHopSamples === "number" ? params.stftHopSamples : null,
    } : {}),
    remove_dc_bin: params.removeDcBin !== false,
    f_min_hz: typeof params.fMinHz === "number" ? params.fMinHz : null,
    f_max_hz: typeof params.fMaxHz === "number" ? params.fMaxHz : null,
    zero_pad_factor: asZeroPadFactor(params.zeroPadFactor),
    component: asTrajectoryComponent(params.component),
    fft_method: asFftMethod(params.fftMethod ??
      (params.methodId === "temporal_fft_incoherent" ? "incoherent_power" : "coherent_mean")),
    operation,
    compute_device: asComputeDevice(params.computeDevice),
    persist_to_results: false,
    target_scope: wireTarget,
  };
}

export function resolveEffectiveModelParametersSi(
  model: AnalyticalModelInstance,
  manifest: AnalyticalModelManifestDto | null | undefined,
): Record<string, number> {
  const out: Record<string, number> = {};
  if (manifest) {
    for (const param of manifest.parameters ?? []) {
      out[param.id] = param.default_value_si;
    }
  }
  for (const [k, v] of Object.entries(model.draftParams)) {
    if (typeof v === "number" && Number.isFinite(v)) {
      out[k] = v;
    }
  }
  return out;
}

export function resolveEvaluateQuantityForModel(
  model: AnalyticalModelInstance,
  manifest: AnalyticalModelManifestDto | null | undefined,
): AnalyticalQuantityKind {
  const explicit = model.samplingSpec.quantity;
  if (typeof explicit === "string" && explicit.trim().length > 0) {
    return explicit as AnalyticalQuantityKind;
  }
  const outputs = manifest?.outputs ?? [];
  if (outputs.some((o) => o.kind === "f0_scalar")) {
    return "f0_scalar";
  }
  if (manifest?.presets?.[0]?.default_quantity) {
    return manifest.presets[0].default_quantity;
  }
  return outputs[0]?.kind ?? "f0_scalar";
}

export function buildEvaluateRequestForModel(
  model: AnalyticalModelInstance,
  manifest: AnalyticalModelManifestDto | null | undefined,
): EvaluateRequestDto {
  const trimmedFormulation = model.formulationId.trim();
  const formulations = manifest?.formulations ?? [];
  const formulationId =
    trimmedFormulation && trimmedFormulation !== "default"
      ? trimmedFormulation
      : formulations.find((f) => f.is_default)?.id ||
        formulations[0]?.id ||
        "uniform_saturated";
  const quantity = resolveEvaluateQuantityForModel(model, manifest);
  const parametersSi = resolveEffectiveModelParametersSi(model, manifest);
  const presetSampling = manifest?.presets?.[0]?.default_sampling;
  const customSampling =
    model.samplingSpec && Object.keys(model.samplingSpec).length > 0
      ? (model.samplingSpec as unknown as SamplingSpecDto)
      : undefined;
  return {
    formulation_id: formulationId,
    enabled_effects: [...model.enabledEffects],
    parameters_si: parametersSi,
    quantity,
    ...(customSampling ? { sampling: customSampling } : presetSampling ? { sampling: presetSampling } : {}),
  };
}

export function datasetKindForAnalyticalQuantity(
  quantity: AnalyticalQuantityKind,
): AnalysisDatasetKind {
  switch (quantity) {
    case "f_of_k":
    case "v_g_of_k":
      return "dispersion_1d";
    case "f_of_kx_ky":
      return "dispersion_2d_ifc";
    case "core_orbit_xy_t":
      return "core_trajectory";
    default:
      return "fmr_spectrum";
  }
}

export function buildAnalyticalModelRecipeFallbackSpec(
  model: AnalyticalModelInstance,
): TrajectoryPipelineSpec {
  return {
    path: `analytical:${model.modelId}`,
    baseline: "raw",
    roi_crop_absorber: false,
    window: "rect",
    zero_pad_factor: 1,
    component: "mz",
    operation: "temporal_fft",
    persist_to_results: false,
  };
}
