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

  const validation = validateTextureReportManifest(manifest);
  if (!validation.valid) {
    return {
      manifest,
      validation,
      request: null,
    };
  }

  const request: TopologicalPptxExportRequestV2 = {
    result_id: params.resultId ?? null,
    run_id: params.runId ?? null,
    folder_path: params.folderPath ?? null,
    output_filename: manifest.outputFilename,
    theme: manifest.theme,
    overwrite: manifest.overwrite,
    include_sections: manifest.includeSections,
    selected_mode_ids:
      params.draft.selectedModeIds.length > 0 ? params.draft.selectedModeIds : undefined,
    compare_run_ids:
      params.draft.compareRunIds.length > 0 ? params.draft.compareRunIds : undefined,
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
