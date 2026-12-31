import type {
  PptxReportSectionIdV2,
  PptxReportThemeV2,
  TextureExecutionProvenanceV2,
  ThieleTrajectoryFitResourceV2,
} from "@/kernel/api/apiTypes";
import type { AnalyzeModuleId } from "@/kernel/analysis/analysisContextTypes";

export type TextureModuleKind =
  | "analysis.core-tracking"
  | "analysis.topological-charge"
  | "analysis.texture-lattice"
  | "analysis.waveguide-transport"
  | "analysis.topological-modes"
  | "analysis.report-export";

export type TextureInputOriginKind =
  | "spatial_trajectory_fields"
  | "texture_monitor_stream"
  | "eigenmode_fields"
  | "driven_response_fields"
  | "skyrmion_v1_report";

export interface TextureInputDescriptor {
  readonly inputId: string;
  readonly sourceId: string;
  readonly origin: TextureInputOriginKind;
  readonly datasetRevision: string;
  readonly hasSpatialFieldFrames: boolean;
  readonly hasMultiCoreTracks?: boolean;
  readonly hasWaveguideMonitors?: boolean;
  readonly hasComplexModeFields?: boolean;
  readonly isSynthetic?: boolean;
  readonly label?: string;
}

export type TextureInputValidationCode =
  | "ok"
  | "missing_inputs"
  | "skyrmion_report_cannot_substitute_spatial_fields"
  | "missing_spatial_field_frames"
  | "missing_waveguide_monitors"
  | "missing_complex_mode_fields"
  | "synthetic_input_blocked";

export interface TextureInputValidationResult {
  readonly allowed: boolean;
  readonly code: TextureInputValidationCode;
  readonly reason: string | null;
  readonly hasSavedFieldFrames: boolean;
  readonly warnings: readonly string[];
}

const SPATIAL_REQUIRED_MODULES: ReadonlySet<TextureModuleKind> = new Set([
  "analysis.texture-lattice",
  "analysis.waveguide-transport",
  "analysis.topological-modes",
]);

/**
 * Validates whether declared inputs satisfy a Stage 3 magnetic-texture module
 * (Spec 35 & Spec 36 §4). In particular, portable `fullmag.skyrmion.v1` JSON
 * reports provide 1D core trajectories and Q(t) only and MUST NEVER substitute
 * for required spatial fields, waveguide monitors, or complex mode vectors.
 */
export function validateTextureModuleInputs(
  moduleId: TextureModuleKind,
  inputs: readonly TextureInputDescriptor[],
  options: { readonly allowSynthetic?: boolean } = {},
): TextureInputValidationResult {
  if (inputs.length === 0) {
    return {
      allowed: false,
      code: "missing_inputs",
      reason: "Select at least one explicit source or analysis output before running.",
      hasSavedFieldFrames: false,
      warnings: [],
    };
  }

  const allowSynthetic = options.allowSynthetic ?? false;
  if (!allowSynthetic && inputs.some((item) => item.isSynthetic === true)) {
    return {
      allowed: false,
      code: "synthetic_input_blocked",
      reason:
        "Synthetic preview fallback datasets cannot be used for quantitative analysis, fitting, or report export.",
      hasSavedFieldFrames: inputs.some((item) => item.hasSpatialFieldFrames),
      warnings: ["Input contains synthetic fallback data."],
    };
  }

  const hasSavedFieldFrames = inputs.some((item) => item.hasSpatialFieldFrames);
  const onlySkyrmionReports = inputs.every((item) => item.origin === "skyrmion_v1_report");

  if (SPATIAL_REQUIRED_MODULES.has(moduleId)) {
    if (onlySkyrmionReports) {
      return {
        allowed: false,
        code: "skyrmion_report_cannot_substitute_spatial_fields",
        reason:
          "A portable fullmag.skyrmion.v1 report contains scalar core trajectories and Q(t) only; it cannot substitute for spatial magnetization fields or monitors required by this module.",
        hasSavedFieldFrames: false,
        warnings: ["Portable skyrmion.v1 report has no spatial field frames."],
      };
    }

    if (moduleId === "analysis.waveguide-transport") {
      const hasMonitors = inputs.some(
        (item) => item.hasWaveguideMonitors === true || item.origin === "texture_monitor_stream",
      );
      if (!hasMonitors && !hasSavedFieldFrames) {
        return {
          allowed: false,
          code: "missing_waveguide_monitors",
          reason:
            "Waveguide Transport requires spatial trajectory fields or configured waveguide monitors.",
          hasSavedFieldFrames: false,
          warnings: [],
        };
      }
    }

    if (moduleId === "analysis.topological-modes") {
      const hasModes = inputs.some(
        (item) =>
          item.hasComplexModeFields === true ||
          item.origin === "eigenmode_fields" ||
          item.origin === "driven_response_fields" ||
          item.hasSpatialFieldFrames,
      );
      if (!hasModes) {
        return {
          allowed: false,
          code: "missing_complex_mode_fields",
          reason:
            "Topological Modes requires spatial eigenmode, driven-response, or trajectory field slices.",
          hasSavedFieldFrames: false,
          warnings: [],
        };
      }
    }

    if (moduleId === "analysis.texture-lattice" && !hasSavedFieldFrames) {
      const hasMultiCore = inputs.some((item) => item.hasMultiCoreTracks === true);
      if (!hasMultiCore) {
        return {
          allowed: false,
          code: "missing_spatial_field_frames",
          reason:
            "Texture Lattice requires multi-core spatial site coordinates or saved magnetization field frames.",
          hasSavedFieldFrames: false,
          warnings: [],
        };
      }
    }
  }

  const warnings: string[] = [];
  if (onlySkyrmionReports) {
    warnings.push(
      "Imported fullmag.skyrmion.v1 report: spatial field overlay and thickness profile Q(z) are unavailable.",
    );
  }

  return {
    allowed: true,
    code: "ok",
    reason: null,
    hasSavedFieldFrames,
    warnings,
  };
}

export type ThieleIdentifiabilityStatus =
  | "calibrated_full"
  | "ratio_only_uncalibrated"
  | "ill_conditioned"
  | "blocked";

export interface ThieleIdentifiabilityInput {
  readonly fit: ThieleTrajectoryFitResourceV2;
  readonly calibratedForceScaleN?: number | null;
  readonly maxConditionNumber?: number;
  readonly timeStepRelativeJitter?: number | null;
  readonly maxTimeStepRelativeJitter?: number;
  readonly assumedTimeAxis?: boolean;
}

export interface ThieleIdentifiabilityAssessment {
  readonly status: ThieleIdentifiabilityStatus;
  readonly hasCalibratedForceScale: boolean;
  readonly conditionNumberOk: boolean;
  readonly timeAxisQualified: boolean;
  readonly reason: string | null;
  readonly warnings: readonly string[];
}

const DEFAULT_MAX_THIELE_CONDITION_NUMBER = 1e6;
const DEFAULT_MAX_DT_JITTER = 1e-6;

/**
 * Evaluates inverse Thiele-equation identifiability per Spec 35 §1.2 & §4.1:
 * requires either qualified gyromagnetic scale G_z(Q) or calibrated external force F_ext,
 * well-conditioned regression matrix, and uniform physical time axis (jitter <= 1e-6).
 */
export function assessThieleFitIdentifiability(
  input: ThieleIdentifiabilityInput,
): ThieleIdentifiabilityAssessment {
  const maxCond = input.maxConditionNumber ?? DEFAULT_MAX_THIELE_CONDITION_NUMBER;
  const maxJitter = input.maxTimeStepRelativeJitter ?? DEFAULT_MAX_DT_JITTER;
  const warnings: string[] = [];

  if (input.assumedTimeAxis === true) {
    return {
      status: "blocked",
      hasCalibratedForceScale: false,
      conditionNumberOk: false,
      timeAxisQualified: false,
      reason:
        "Physical velocity and Thiele parameters are blocked when time axis is assumed_1ps without recorded timestamps.",
      warnings: ["Unverified time axis (assumed_1ps)."],
    };
  }

  if (
    input.timeStepRelativeJitter !== null &&
    input.timeStepRelativeJitter !== undefined &&
    (!Number.isFinite(input.timeStepRelativeJitter) || input.timeStepRelativeJitter > maxJitter)
  ) {
    return {
      status: "blocked",
      hasCalibratedForceScale: false,
      conditionNumberOk: false,
      timeAxisQualified: false,
      reason: `Non-uniform sampling interval jitter (${input.timeStepRelativeJitter}) exceeds ${maxJitter} tolerance.`,
      warnings: ["Time-step uniformity check failed."],
    };
  }

  const cond = input.fit.condition_number;
  const conditionNumberOk =
    cond === null || cond === undefined || (Number.isFinite(cond) && cond > 0 && cond <= maxCond);
  if (!conditionNumberOk) {
    return {
      status: "ill_conditioned",
      hasCalibratedForceScale: false,
      conditionNumberOk: false,
      timeAxisQualified: true,
      reason: `Thiele regression design matrix is ill-conditioned (kappa = ${String(cond)} > ${maxCond}).`,
      warnings: ["Reduce polynomial order or supply richer trajectory excitation before trusting fitted tensors."],
    };
  }

  const hasGz =
    input.fit.gyromagnetic_z !== null &&
    Number.isFinite(input.fit.gyromagnetic_z) &&
    Math.abs(input.fit.gyromagnetic_z) > 0;
  const hasCalibratedForce =
    input.calibratedForceScaleN !== null &&
    input.calibratedForceScaleN !== undefined &&
    Number.isFinite(input.calibratedForceScaleN) &&
    input.calibratedForceScaleN > 0;

  const hasCalibratedForceScale =
    (hasGz || hasCalibratedForce) && input.fit.fit_regime !== "ratio_only_uncalibrated";

  if (!input.fit.hall_angle_qualified) {
    warnings.push(
      input.fit.hall_angle_gate_reason ??
        "Skyrmion Hall angle did not satisfy stationarity/GLS qualification gate.",
    );
  }

  if (!hasCalibratedForceScale) {
    warnings.push(
      "Neither qualified G_z(Q) nor calibrated external force scale F_ext is available; only dimensionless tensor ratios are identifiable.",
    );
    return {
      status: "ratio_only_uncalibrated",
      hasCalibratedForceScale: false,
      conditionNumberOk: true,
      timeAxisQualified: true,
      reason: null,
      warnings,
    };
  }

  return {
    status: "calibrated_full",
    hasCalibratedForceScale: true,
    conditionNumberOk: true,
    timeAxisQualified: true,
    reason: null,
    warnings,
  };
}

export interface TextureLiveSubscriptionState {
  readonly monitorId: string;
  readonly subscriptionId: string | null;
  readonly connected: boolean;
  readonly lastRevision: number;
  readonly lastFrameId: string | null;
  readonly lagFrames: number;
  readonly droppedFrames: number;
  readonly gapCount: number;
  readonly requiresSnapshotRefresh: boolean;
}

export interface TextureRevisionEvent {
  readonly monitorId: string;
  readonly revision: number;
  readonly frameId?: string | null;
  readonly lagFrames?: number;
  readonly droppedFrames?: number;
  readonly gapCount?: number;
  readonly reconnected?: boolean;
}

/** Creates an initial revision-driven WebSocket subscription state (zero polling). */
export function createTextureLiveSubscriptionState(
  monitorId: string,
  subscriptionId: string | null = null,
): TextureLiveSubscriptionState {
  return {
    monitorId,
    subscriptionId,
    connected: subscriptionId !== null,
    lastRevision: 0,
    lastFrameId: null,
    lagFrames: 0,
    droppedFrames: 0,
    gapCount: 0,
    requiresSnapshotRefresh: false,
  };
}

/**
 * Applies a WebSocket revision invalidation event for a subscribed texture monitor.
 * Monotonically ignores stale revisions and flags HTTP snapshot recovery on reconnect.
 */
export function applyTextureRevisionEvent(
  state: TextureLiveSubscriptionState,
  event: TextureRevisionEvent,
): TextureLiveSubscriptionState {
  if (event.monitorId !== state.monitorId) {
    return state;
  }
  if (!event.reconnected && event.revision <= state.lastRevision) {
    return state;
  }
  return {
    ...state,
    connected: true,
    lastRevision: Math.max(state.lastRevision, event.revision),
    lastFrameId: event.frameId !== undefined ? event.frameId : state.lastFrameId,
    lagFrames: event.lagFrames ?? state.lagFrames,
    droppedFrames: event.droppedFrames ?? state.droppedFrames,
    gapCount: event.gapCount ?? state.gapCount,
    requiresSnapshotRefresh: event.reconnected === true || event.revision > state.lastRevision,
  };
}

export function markTextureSubscriptionDetached(
  state: TextureLiveSubscriptionState,
): TextureLiveSubscriptionState {
  return {
    ...state,
    subscriptionId: null,
    connected: false,
    requiresSnapshotRefresh: false,
  };
}

export interface TextureReportSectionDescriptor {
  readonly id: PptxReportSectionIdV2;
  readonly slideLabel: string;
  readonly title: string;
  readonly description: string;
}

export const ALL_TEXTURE_REPORT_SECTIONS: readonly TextureReportSectionDescriptor[] = [
  {
    id: "title_provenance",
    slideLabel: "Slide 1",
    title: "Title & Execution Provenance",
    description:
      "Study identity, material parameters, requested vs resolved backend/device/precision, and dataset SHA-256.",
  },
  {
    id: "equilibrium_topology",
    slideLabel: "Slide 2",
    title: "Equilibrium State & Topological Invariants",
    description:
      "2D m0 slice, radial mz(r) or thickness Q(z) profile, and verified Q, trust, P, C, W, helicity, R0, r_core, E_core table.",
  },
  {
    id: "spectrum_multiplets",
    slideLabel: "Slide 3",
    title: "Excitation Spectrum & Azimuthal Multiplets",
    description:
      "Helical susceptibility, circular dichroism D_CD(f), multiplet parabola f(n_r, m), and lattice order summary.",
  },
  {
    id: "classification_table",
    slideLabel: "Slide 4",
    title: "Mode / Trajectory Classification Table",
    description:
      "Paginated (<= 14 rows/slide) quantum numbers (n_r, m, n_z), purity, rotary asymmetry, alpha_eff, and Q_factor.",
  },
  {
    id: "mode_deep_dive_cards",
    slideLabel: "Slides 5+",
    title: "Selected Mode / Core 2x2 Deep-Dive Cards",
    description:
      "Amplitude, masked twilight phase, polar (r, phi) map or (s, u) profile, and radial harmonic spectrum.",
  },
  {
    id: "nonlinear_lattice_waveguide",
    slideLabel: "Slide N-1",
    title: "Dynamics, Waveguide, Thiele, Lattice & 3MS",
    description:
      "Core orbits, Thiele fit, Welch bicoherence channels, Voronoi 5-7 defects, waveguide T(f)/R(f), and W0-W5 protocol.",
  },
  {
    id: "validity_limitations_bibliography",
    slideLabel: "Slide N",
    title: "Validity Scope, Limitations & DOI Bibliography",
    description:
      "Explicit ANALYTIC MODEL / APPROXIMATE / NOT VERIFIED disclosures, sampling tolerances, skipped sections, and DOIs.",
  },
];

export type TextureReportPlotProvenanceKind = "ui_capture" | "data_render";

export interface TextureReportPlotEntry {
  readonly plotId: string;
  readonly sectionId: PptxReportSectionIdV2;
  readonly label: string;
  readonly provenanceKind: TextureReportPlotProvenanceKind;
  readonly captionPrefix: "zrzut widoku UI" | "render z zapisanych danych";
  readonly sourceInstanceId: string;
  readonly outputRevision: string;
  readonly sha256?: string | null;
}

export interface TextureReportInputRevisionBinding {
  readonly resultId?: string;
  readonly resultCacheKey?: string;
  readonly instanceId: string;
  readonly moduleId: AnalyzeModuleId;
  readonly sourceId: string;
  readonly runId?: string | null;
  readonly stageId?: string | null;
  readonly outputId: string;
  readonly datasetRevision: string;
  readonly sourceSha256?: string | null;
  readonly isSynthetic?: boolean;
  readonly label: string;
}

export interface TextureReportMetricEntry {
  readonly metricId: string;
  readonly label: string;
  readonly value: number | string | null;
  readonly unit: string;
  readonly sourceInstanceId: string;
  readonly datasetRevision: string;
  readonly qualification: "verified" | "diagnostic" | "analytic_model" | "approximate" | "not_verified";
}

export interface TextureReportProvenanceManifest {
  readonly schemaVersion: "fullmag.report_manifest.v1";
  readonly title: string;
  readonly outputFilename: string;
  readonly theme: PptxReportThemeV2;
  readonly overwrite: boolean;
  readonly aspectRatio: "16:9";
  readonly includeSections: readonly PptxReportSectionIdV2[];
  readonly inputBindings: readonly TextureReportInputRevisionBinding[];
  readonly metrics: readonly TextureReportMetricEntry[];
  readonly plots: readonly TextureReportPlotEntry[];
  readonly warnings: readonly string[];
  readonly solverExecution: {
    readonly requested: string;
    readonly resolved: string;
    readonly discretization: "fdm" | "fem";
    readonly precision?: string;
  };
  readonly analysisExecution: TextureExecutionProvenanceV2;
  readonly pythonScript: string;
}

export interface TextureReportManifestValidation {
  readonly valid: boolean;
  readonly errors: readonly string[];
  readonly warnings: readonly string[];
}

export function isSafeReportFilename(filename: string): boolean {
  const trimmed = filename.trim();
  if (!trimmed || !trimmed.toLowerCase().endsWith(".pptx")) return false;
  if (trimmed.includes("..") || trimmed.includes("/") || trimmed.includes("\\")) return false;
  if (trimmed.includes("\0")) return false;
  return /^[A-Za-z0-9._-]+$/.test(trimmed);
}

export function captionForPlotProvenance(
  kind: TextureReportPlotProvenanceKind,
): "zrzut widoku UI" | "render z zapisanych danych" {
  return kind === "ui_capture" ? "zrzut widoku UI" : "render z zapisanych danych";
}

export function generateTextureReportPythonScript(params: {
  readonly selectedModeIds?: readonly string[];
  readonly captureDigests?: readonly string[];
  readonly overwrite?: boolean;
  readonly title: string;
  readonly outputFilename: string;
  readonly theme: PptxReportThemeV2;
  readonly includeSections: readonly PptxReportSectionIdV2[];
  readonly inputBindings: readonly TextureReportInputRevisionBinding[];
  readonly solverExecution: TextureReportProvenanceManifest["solverExecution"];
  readonly analysisExecution: TextureExecutionProvenanceV2;
}): string {
  const settings = JSON.stringify({
    title: params.title, output_path: params.outputFilename, theme: params.theme,
    include_sections: params.includeSections, selected_mode_ids: params.selectedModeIds ?? [],
    overwrite: params.overwrite ?? false, capture_digests: params.captureDigests ?? [],
    solver_execution: params.solverExecution, analysis_execution: params.analysisExecution,
    inputs: params.inputBindings.map(item => ({
      result_id: item.resultId, cache_key: item.resultCacheKey,
      source_id: item.sourceId, run_id: item.runId, stage_id: item.stageId,
      dataset_revision: item.datasetRevision, content_sha256: item.sourceSha256,
      instance_id: item.instanceId, module_id: item.moduleId, output_id: item.outputId,
    })),
  }).replaceAll("\\", "\\\\").replaceAll("'", "\\'");

  return [
    "import argparse",
    "import json",
    "from pathlib import Path",
    "from fullmag.analysis.textures.report_job import export_texture_report",
    "",
    `settings = json.loads('${settings}')`,
    "parser = argparse.ArgumentParser(description='Export the measured Fullmag texture result')",
    "parser.add_argument('measurement', type=Path, help='JSON with manifest, measured samples and any comparison_results')",
    "args = parser.parse_args()",
    "data = json.loads(args.measurement.read_text(encoding='utf-8'))",
    "primary = data['manifest']",
    "comparisons = data.get('comparison_results', [])",
    "records = [primary, *comparisons]",
    "by_id = {row['result_id']: row for row in records}",
    "inputs = settings.pop('inputs')",
    "if (not inputs or inputs[0].get('result_id') != primary['result_id'] or len(records) != len(by_id)",
    "        or set(by_id) != {item.get('result_id') for item in inputs}):",
    "    raise ValueError('Result binding differs from the selected measurements')",
    "for item in inputs:",
    "    row = by_id[item['result_id']]",
    "    source = row['source']",
    "    if (not item.get('cache_key') or row.get('cache_key') != item['cache_key']",
    "            or row.get('completeness', {}).get('is_complete') is not True",
    "            or any(item.get(k) is not None and source.get(k) != item[k]",
    "                   for k in ('source_id', 'run_id', 'stage_id', 'dataset_revision', 'content_sha256'))):",
    "        raise ValueError('Measurement binding differs from the selected dataset')",
    "digests = settings.pop('capture_digests')",
    "captures = data.get('ui_captures', []) if digests else []",
    "if [capture.get('sha256') for capture in captures] != digests:",
    "    raise ValueError('UI captures differ from the selected views')",
    "receipt = export_texture_report({",
    "    **settings, 'manifest': primary, 'samples': data.get('samples', []),",
    "    'report_preview': data.get('report_preview'), 'comparison_results': comparisons,",
    "    'ui_captures': captures,",
    "})",
    "print(receipt)",
    "",
  ].join("\n");
}

export function buildTextureReportProvenanceManifest(params: {
  readonly selectedModeIds?: readonly string[];
  readonly captureDigests?: readonly string[];
  readonly title: string;
  readonly outputFilename: string;
  readonly theme: PptxReportThemeV2;
  readonly overwrite?: boolean;
  readonly includeSections: readonly PptxReportSectionIdV2[];
  readonly inputBindings: readonly TextureReportInputRevisionBinding[];
  readonly metrics: readonly TextureReportMetricEntry[];
  readonly plots: readonly Omit<TextureReportPlotEntry, "captionPrefix">[];
  readonly warnings?: readonly string[];
  readonly solverExecution: TextureReportProvenanceManifest["solverExecution"];
  readonly analysisExecution: TextureExecutionProvenanceV2;
}): TextureReportProvenanceManifest {
  const plots: TextureReportPlotEntry[] = params.plots.map((plot) => ({
    ...plot,
    captionPrefix: captionForPlotProvenance(plot.provenanceKind),
  }));

  const pythonScript = generateTextureReportPythonScript({
    selectedModeIds: params.selectedModeIds,
    captureDigests: params.captureDigests,
    overwrite: params.overwrite,
    title: params.title,
    outputFilename: params.outputFilename,
    theme: params.theme,
    includeSections: params.includeSections,
    inputBindings: params.inputBindings,
    solverExecution: params.solverExecution,
    analysisExecution: params.analysisExecution,
  });

  return {
    schemaVersion: "fullmag.report_manifest.v1",
    title: params.title,
    outputFilename: params.outputFilename,
    theme: params.theme,
    overwrite: params.overwrite ?? false,
    aspectRatio: "16:9",
    includeSections: [...params.includeSections],
    inputBindings: [...params.inputBindings],
    metrics: [...params.metrics],
    plots,
    warnings: [...(params.warnings ?? [])],
    solverExecution: { ...params.solverExecution },
    analysisExecution: { ...params.analysisExecution },
    pythonScript,
  };
}

/**
 * Validates that every number, plot, warning, and Python snippet in a report manifest
 * is strictly bound to an explicit non-synthetic input revision and valid execution provenance
 * (Spec 35 §5.2 & Spec 36 §4).
 */
export function validateTextureReportManifest(
  manifest: TextureReportProvenanceManifest,
): TextureReportManifestValidation {
  const errors: string[] = [];
  const warnings = [...manifest.warnings];

  if (!isSafeReportFilename(manifest.outputFilename)) {
    errors.push(
      "Output filename must be a simple .pptx basename without directory traversal or path separators.",
    );
  }
  if (manifest.includeSections.length === 0) {
    errors.push("Select at least one PPTX report section.");
  }
  if (manifest.inputBindings.length === 0) {
    errors.push("Bind at least one explicit analysis input revision before exporting.");
  }
  if (!manifest.solverExecution.requested.trim() || !manifest.solverExecution.resolved.trim()) {
    errors.push("Solver execution provenance must record both requested and resolved modes.");
  }
  if (
    !manifest.analysisExecution.requested_execution.trim() ||
    !manifest.analysisExecution.resolved_execution.trim()
  ) {
    errors.push("Analysis execution provenance must record both requested and resolved modes.");
  }

  const bindingByInstance = new Map<string, TextureReportInputRevisionBinding>();
  for (const binding of manifest.inputBindings) {
    if (binding.isSynthetic === true) {
      errors.push(`Synthetic fallback input '${binding.instanceId}' cannot be exported in a report.`);
    }
    if (!binding.datasetRevision.trim()) {
      errors.push(`Input '${binding.instanceId}' is missing an exact datasetRevision.`);
    }
    bindingByInstance.set(binding.instanceId, binding);
  }

  for (const metric of manifest.metrics) {
    const bound = bindingByInstance.get(metric.sourceInstanceId);
    if (!bound) {
      errors.push(`Metric '${metric.metricId}' references unbound instance '${metric.sourceInstanceId}'.`);
    } else if (bound.datasetRevision !== metric.datasetRevision) {
      errors.push(
        `Metric '${metric.metricId}' revision '${metric.datasetRevision}' does not match bound input revision '${bound.datasetRevision}'.`,
      );
    }
  }

  for (const plot of manifest.plots) {
    const bound = bindingByInstance.get(plot.sourceInstanceId);
    if (!bound) {
      errors.push(`Plot '${plot.plotId}' references unbound instance '${plot.sourceInstanceId}'.`);
    } else if (bound.datasetRevision !== plot.outputRevision) {
      errors.push(
        `Plot '${plot.plotId}' revision '${plot.outputRevision}' does not match bound input revision '${bound.datasetRevision}'.`,
      );
    }
    if (plot.provenanceKind === "ui_capture" && (!plot.sha256 || !plot.sha256.trim())) {
      errors.push(`UI capture plot '${plot.plotId}' requires a verified PNG SHA-256 digest.`);
    }
    const expectedPrefix = captionForPlotProvenance(plot.provenanceKind);
    if (plot.captionPrefix !== expectedPrefix) {
      errors.push(
        `Plot '${plot.plotId}' caption prefix '${plot.captionPrefix}' mismatches provenance '${plot.provenanceKind}'.`,
      );
    }
  }

  if (!manifest.pythonScript.trim()) {
    errors.push("Canonical editable Python export script is missing.");
  }

  return {
    valid: errors.length === 0,
    errors,
    warnings,
  };
}
