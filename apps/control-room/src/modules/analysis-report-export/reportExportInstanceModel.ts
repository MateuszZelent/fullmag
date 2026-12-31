import type {
  PptxReportSectionIdV2,
  PptxReportThemeV2,
  PptxUiCaptureAttachmentV2,
  TextureExecutionProvenanceV2,
  TopologicalPptxExportReceiptV2,
  TopologicalPptxExportRequestV2,
} from "@/kernel/api/apiTypes";
import {
  ALL_TEXTURE_REPORT_SECTIONS,
  buildTextureReportProvenanceManifest,
  validateTextureReportManifest,
  type TextureReportInputRevisionBinding,
  type TextureReportManifestValidation,
  type TextureReportMetricEntry,
  type TextureReportPlotEntry,
  type TextureReportProvenanceManifest,
} from "@/shared/domain/analysis/magneticTextureInstances";

export interface ReportExportDraftParams {
  readonly title: string;
  readonly outputFilename: string;
  readonly theme: PptxReportThemeV2;
  readonly overwrite: boolean;
  readonly includeSections: readonly PptxReportSectionIdV2[];
  readonly attachUiCaptures: boolean;
  readonly selectedModeIds: readonly string[];
  readonly compareRunIds: readonly string[];
}

export const DEFAULT_REPORT_EXPORT_PARAMS: ReportExportDraftParams = {
  title: "Fullmag Analysis Report",
  outputFilename: "fullmag_analysis_report.pptx",
  theme: "publication_light",
  overwrite: false,
  includeSections: ALL_TEXTURE_REPORT_SECTIONS.map((section) => section.id),
  attachUiCaptures: false,
  selectedModeIds: [],
  compareRunIds: [],
};

export interface PreparedReportExportBundle {
  readonly manifest: TextureReportProvenanceManifest;
  readonly validation: TextureReportManifestValidation;
  readonly request: TopologicalPptxExportRequestV2 | null;
}

/**
 * Prepares a strictly provenance-bound 7-section 16:9 ECMA-376 `.pptx` export request
 * and canonical editable Python script (Spec 35 §5 & Spec 36 §4).
 * Returns `request: null` if validation fails (e.g. synthetic input, unbound revision,
 * path traversal, or missing UI capture SHA-256).
 */
export function prepareReportExportBundle(params: {
  readonly draft: ReportExportDraftParams;
  readonly inputBindings: readonly TextureReportInputRevisionBinding[];
  readonly metrics: readonly TextureReportMetricEntry[];
  readonly plots: readonly Omit<TextureReportPlotEntry, "captionPrefix">[];
  readonly warnings?: readonly string[];
  readonly uiCaptureAttachments?: readonly PptxUiCaptureAttachmentV2[];
  readonly solverExecution: TextureReportProvenanceManifest["solverExecution"];
  readonly analysisExecution: TextureExecutionProvenanceV2;
  readonly resultId?: string | null;
  readonly runId?: string | null;
  readonly folderPath?: string | null;
}): PreparedReportExportBundle {
  const manifest = buildTextureReportProvenanceManifest({
    title: params.draft.title,
    selectedModeIds: params.draft.selectedModeIds,
    captureDigests: params.draft.attachUiCaptures
      ? params.uiCaptureAttachments?.map(item => item.sha256)
      : undefined,
    outputFilename: params.draft.outputFilename,
    theme: params.draft.theme,
    overwrite: params.draft.overwrite,
    includeSections: params.draft.includeSections,
    inputBindings: params.inputBindings,
    metrics: params.metrics,
    plots: params.plots,
    warnings: params.warnings,
    solverExecution: params.solverExecution,
    analysisExecution: params.analysisExecution,
  });

  const checked = validateTextureReportManifest(manifest);
  const errors = [...checked.errors];
  const byResult = new Map<string, TextureReportInputRevisionBinding>();
  for (const binding of manifest.inputBindings) {
    const id = binding.resultId;
    if (!id?.trim() || !binding.resultCacheKey?.trim() || !binding.sourceId.trim()) {
      errors.push("Bind each input to a measured texture result before exporting.");
      continue;
    }
    const previous = byResult.get(id);
    if (previous && (previous.resultCacheKey !== binding.resultCacheKey ||
        previous.sourceId !== binding.sourceId || previous.datasetRevision !== binding.datasetRevision ||
        previous.stageId !== binding.stageId || previous.runId !== binding.runId ||
        previous.sourceSha256 !== binding.sourceSha256)) {
      errors.push("One report result refers to conflicting measurements.");
    }
    byResult.set(id, binding);
  }
  const [primary, ...comparisons] = byResult.keys();
  if (params.resultId != null && primary !== params.resultId) {
    errors.push("Select the first bound result as the primary measurement.");
  }
  if (params.draft.compareRunIds?.length) {
    errors.push("Use measured result bindings for comparisons. Run IDs cannot identify a measurement.");
  }
  if (params.draft.attachUiCaptures && (!params.uiCaptureAttachments?.length ||
      params.uiCaptureAttachments.some(item => !/^[a-f0-9]{64}$/i.test(item.sha256)))) {
    errors.push("Attach a verified view capture or disable captures.");
  }
  const validation = { ...checked, valid: errors.length === 0, errors };
  const binding = primary ? byResult.get(primary) : undefined;
  if (!primary || !binding || !validation.valid) return { manifest, validation, request: null };

  const request: TopologicalPptxExportRequestV2 = {
    result_id: primary,
    expected_result_cache_key: binding.resultCacheKey,
    expected_dataset_revision: binding.datasetRevision,
    comparison_result_ids: comparisons,
    output_filename: manifest.outputFilename,
    theme: manifest.theme,
    overwrite: manifest.overwrite,
    include_sections: manifest.includeSections,
    selected_mode_ids:
      params.draft.selectedModeIds.length > 0 ? params.draft.selectedModeIds : undefined,
    ui_capture_attachments:
      params.draft.attachUiCaptures && params.uiCaptureAttachments
        ? params.uiCaptureAttachments
        : undefined,
    title: manifest.title,
  };

  return {
    manifest,
    validation,
    request,
  };
}

export interface ReportExportWorkspaceState {
  readonly bundle: PreparedReportExportBundle;
  readonly lastReceipt: TopologicalPptxExportReceiptV2 | null;
  readonly exportError: string | null;
}
