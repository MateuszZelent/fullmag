"use client";

import { useContext, useState, type CSSProperties, type JSX } from "react";
import { CheckCircle2, Copy, Download, FileSpreadsheet, Presentation } from "lucide-react";

import { KernelContext } from "@/kernel/KernelContext";
import type { PptxReportSectionIdV2, PptxUiCaptureAttachmentV2 } from "@/kernel/api/apiTypes";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/shared/ui/Dialog";

import {
  ALL_PPTX_SECTIONS,
  buildMagneticTexturesPythonScript,
  triggerBrowserBlobDownload,
} from "../magneticTexturesModel";
import { magneticTexturesStore, useMagneticTexturesSelector } from "../magneticTexturesStore";
import { computeBytesSha256Hex, downloadVerifiedTextureReport } from "../magneticTexturesReportDownload";
export { sha256HexSync } from "../magneticTexturesReportDownload";

const SWEEP_TABLE_LABELS = {
  "--fm-magtex-label-2": '"Parameter"',
  "--fm-magtex-label-3": '"Cores"',
  "--fm-magtex-label-4": '"Mean |v| (m/s)"',
  "--fm-magtex-label-5": '"θ_SkH (deg)"',
  "--fm-magtex-label-6": '"f_gyro (GHz)"',
  "--fm-magtex-label-7": '"Δf doublet (MHz)"',
  "--fm-magtex-label-8": '"Status"',
} as CSSProperties;

export async function captureWorkspaceCanvasBase64(): Promise<readonly PptxUiCaptureAttachmentV2[]> {
  if (typeof document === "undefined") return [];
  const canvas = document.querySelector<HTMLCanvasElement>(
    "[data-testid='magtex-polar-unwrapped-canvas'], [data-testid='magtex-lattice-voronoi-canvas']",
  );
  if (!canvas || typeof canvas.toBlob !== "function") return [];

  const blob = await new Promise<Blob | null>((resolve) => {
    canvas.toBlob((b) => resolve(b), "image/png");
  });
  if (!blob) return [];

  const bytes = new Uint8Array(await blob.arrayBuffer());
  if (bytes.byteLength === 0) return [];
  let binary = "";
  for (let i = 0; i < bytes.length; i += 1) {
    binary += String.fromCharCode(bytes[i] ?? 0);
  }
  const pngBase64 = typeof btoa === "function" ? btoa(binary) : "";
  if (!pngBase64) return [];

  const sha256 = await computeBytesSha256Hex(bytes);

  return [
    {
      slot_id: "ui-workspace-canvas",
      label: "Interactive Control Room Canvas2D capture (provenance: ui_capture)",
      png_base64: pngBase64,
      sha256,
    },
  ];
}

export function ReportDomainView(): JSX.Element {
  const kernel = useContext(KernelContext);
  const [downloading, setDownloading] = useState(false);
  const [downloadError, setDownloadError] = useState<string | null>(null);
  const sweepRows = useMagneticTexturesSelector((s) => s.sweepRows);
  const sourceDatasetLabel = useMagneticTexturesSelector((s) => s.sourceDatasetLabel);
  const classifierConfig = useMagneticTexturesSelector((s) => s.classifierConfig);
  const reportConfig = useMagneticTexturesSelector((s) => s.reportConfig);

  const downloadReport = async () => {
    if (!kernel?.api || !reportConfig.lastReceipt || downloading) return;
    setDownloading(true);
    setDownloadError(null);
    try {
      await downloadVerifiedTextureReport(
        reportConfig.lastReceipt,
        reportId => kernel.api.analysis.reports.fetchPptx(reportId),
      );
    } catch (error) {
      setDownloadError(error instanceof Error ? error.message : "Report download failed.");
    } finally {
      setDownloading(false);
    }
  };
  const reportResults = useMagneticTexturesSelector((s) => s.reportResults);
  const provenance = useMagneticTexturesSelector((s) => s.provenance);
  const [copiedScript, setCopiedScript] = useState(false);

  const pythonScript = buildMagneticTexturesPythonScript({
    sourceLabel: sourceDatasetLabel,
    classifier: classifierConfig,
    reportTheme: reportConfig.theme,
    outputPptxFilename: reportConfig.outputFilename,
    analysis: magneticTexturesStore.getLastAnalysis(),
    selectedModeIds: magneticTexturesStore.getSnapshot().selectedModeId ? [magneticTexturesStore.getSnapshot().selectedModeId!] : [],
    sections: reportConfig.includeSections,
  });

  const handleCopyPython = async () => {
    if (typeof navigator !== "undefined" && navigator.clipboard) {
      await navigator.clipboard.writeText(pythonScript);
    }
    setCopiedScript(true);
    setTimeout(() => setCopiedScript(false), 1800);
  };

  const handleDownloadPython = () => {
    const blob = new Blob([pythonScript], { type: "text/x-python;charset=utf-8" });
    triggerBrowserBlobDownload(blob, "magnetic_textures_workflow.py");
  };

  const toggleSection = (sectionId: PptxReportSectionIdV2) => {
    const current = reportConfig.includeSections;
    const next = current.includes(sectionId)
      ? current.filter((id) => id !== sectionId)
      : [...current, sectionId];
    if (next.length > 0) {
      magneticTexturesStore.patchReportConfig({ includeSections: next });
    }
  };

  const handleExecuteExport = async () => {
    try {
      const captures = reportConfig.attachUiCapture ? magneticTexturesStore.getUiCaptures() : [];
      await magneticTexturesStore.exportPptxReport(kernel?.api, captures);
    } catch {
      // The store exposes the error in the export dialog.
    }
  };

  return (
    <div style={{ display: "flex", flexDirection: "column", gap: "var(--fm-space-3)" }}>
      <section className="fm-magtex-card" aria-label="Presentation export and provenance summary">
        <label>Measured result <select value={reportConfig.resultId ?? ""} onChange={e=>magneticTexturesStore.selectReportResult(e.target.value)}>
          <option value="" disabled>Select a result</option>
          {reportResults.map(r=><option key={r.id} value={r.id}>{r.operation} · {r.id}{r.complete ? "" : " · incomplete"}</option>)}
        </select></label>
        <div className="fm-magtex-card__header">
          <div>
            <h3 className="fm-magtex-card__title">
              Automated 16:9 ECMA-376 PowerPoint (.pptx) Scientific Deck &amp; Provenance
            </h3>
            <p className="fm-magtex-card__subtitle">
              Discretization: {provenance.discretization} · Execution:{" "}
              {provenance.requested_execution} → {provenance.resolved_execution} · Analysis device:{" "}
              {provenance.analysis_device} · Phasor: {classifierConfig.phasorConvention}
            </p>
          </div>
          <button
            type="button"
            className="fm-magtex-btn fm-magtex-btn--primary"
            data-testid="magtex-open-pptx-dialog-btn"
            onClick={() => magneticTexturesStore.patchReportConfig({ dialogOpen: true })}
          >
            <Presentation size={13} />
            Export Presentation (.pptx)…
          </button>
        </div>

        {reportConfig.lastReceipt ? (
          <div
            className="fm-magtex-card"
            data-testid="magtex-pptx-receipt-banner"
            style={{ borderColor: "var(--fm-success)" }}
          >
            <div style={{ display: "flex", alignItems: "center", gap: "var(--fm-space-2)" }}>
              <CheckCircle2 size={15} />
              <div>
                <strong>Verified OOXML Presentation Receipt</strong>:{" "}
                <span className="fm-magtex-mono">{reportConfig.lastReceipt.output_path}</span> (
                {reportConfig.lastReceipt.slide_count} slides,{" "}
                {(reportConfig.lastReceipt.size_bytes / 1024).toFixed(1)} KiB, theme{" "}
                <span className="fm-magtex-mono">{reportConfig.lastReceipt.theme}</span>, ZIP/XML
                integrity:{" "}
                <span className="fm-magtex-mono">
                  {reportConfig.lastReceipt.verified_zip_integrity ? "PASS" : "UNVERIFIED"}
                </span>
                , SHA-256:{" "}
                <span className="fm-magtex-mono">
                  {reportConfig.lastReceipt.sha256.slice(0, 16)}…
                </span>
                )
              </div>
            </div>
            <button type="button" className="fm-magtex-btn" disabled={!kernel?.api || downloading}
              onClick={() => void downloadReport()} data-testid="magtex-download-pptx">
              <Download size={14} /> {downloading ? "Verifying download…" : "Download verified .pptx"}
            </button>
            {downloadError ? <p role="alert">{downloadError}</p> : null}
          </div>
        ) : null}
      </section>

      <section
        className="fm-magtex-card fm-magtex-region"
        aria-label="Multi-run parametric sweep comparison"
      >
        <div className="fm-magtex-card__header">
          <h3 className="fm-magtex-card__title">
            <FileSpreadsheet size={14} style={{ verticalAlign: "text-bottom", marginInlineEnd: "6px" }} />
            Multi-Run &amp; Parametric Sweep Comparison
          </h3>
          <span className="fm-magtex-pill">{sweepRows.length} runs</span>
        </div>
        <div
          className="fm-magtex-table-wrap"
          tabIndex={0}
          role="region"
          aria-labelledby="magtex-sweep-caption"
        >
          <table className="fm-magtex-table" style={SWEEP_TABLE_LABELS}>
            <caption id="magtex-sweep-caption">
              Cross-run topological charge survival, steady drift speed, Skyrmion Hall angle, and gyroscopic doublet splitting
            </caption>
            <thead>
              <tr>
                <th scope="col">Run</th>
                <th scope="col">Parameter</th>
                <th scope="col">Cores</th>
                <th scope="col">Mean |v| (m/s)</th>
                <th scope="col">θ_SkH (deg)</th>
                <th scope="col">f_G candidate (GHz)</th>
                <th scope="col">Δf doublet (MHz)</th>
                <th scope="col">Status</th>
              </tr>
            </thead>
            <tbody>
              {sweepRows.map((row) => (
                <tr key={row.runId}>
                  <th scope="row">{row.label}</th>
                  <td className="fm-magtex-mono">
                    {row.parameterName} {row.parameterValue != null ? row.parameterValue.toExponential(2) : "—"} {row.parameterUnit}
                  </td>
                  <td className="fm-magtex-mono">{row.coreCount}</td>
                  <td className="fm-magtex-mono">
                    {row.meanSpeedMS !== null ? row.meanSpeedMS.toFixed(2) : "—"}
                  </td>
                  <td className="fm-magtex-mono">
                    {row.hallAngleDeg !== null ? row.hallAngleDeg.toFixed(1) : "—"}
                  </td>
                  <td className="fm-magtex-mono">
                    {row.gyrotropicFreqGHz !== null ? row.gyrotropicFreqGHz.toFixed(2) : "—"}
                  </td>
                  <td className="fm-magtex-mono">
                    {row.doubletSplittingMHz !== null ? row.doubletSplittingMHz.toFixed(0) : "—"}
                  </td>
                  <td>
                    <span
                      className={
                        row.status === "ok"
                          ? "fm-magtex-pill fm-magtex-pill--qualified"
                          : "fm-magtex-pill fm-magtex-pill--diagnostic"
                      }
                    >
                      {row.status}
                    </span>
                    {row.error ? <span title={row.error}> {row.error}</span> : null}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      </section>

      <section
        className="fm-magtex-card fm-magtex-region"
        aria-label="Reproducible canonical Python script"
      >
        <div className="fm-magtex-card__header">
          <div>
            <h3 className="fm-magtex-card__title">Reproducible Python DSL &amp; Headless PPTX Script</h3>
            <p className="fm-magtex-card__subtitle">
              Canonical stage-first <span className="fm-magtex-mono">fm.study(world)</span> +{" "}
              <span className="fm-magtex-mono">fm.analysis.export_topological_excitation_pptx</span>{" "}
              workflow (runs identically in CLI/Jupyter without browser capture).
            </p>
          </div>
          <div style={{ display: "flex", gap: "var(--fm-space-1-5)" }}>
            <button
              type="button"
              className="fm-magtex-btn"
              data-testid="magtex-copy-python-btn"
              onClick={() => {
                void handleCopyPython();
              }}
            >
              <Copy size={12} />
              {copiedScript ? "Copied!" : "Copy Python"}
            </button>
            <button type="button" className="fm-magtex-btn" onClick={handleDownloadPython}>
              <Download size={12} />
              Download .py
            </button>
          </div>
        </div>
        <pre className="fm-magtex-code" data-testid="magtex-python-script-preview">
          <code>{pythonScript}</code>
        </pre>
      </section>

      <Dialog
        open={reportConfig.dialogOpen}
        onOpenChange={(open) => magneticTexturesStore.patchReportConfig({ dialogOpen: open })}
      >
        <DialogContent data-testid="magtex-pptx-export-dialog">
          <DialogHeader>
            <DialogTitle>Export Topological Excitation Presentation (.pptx)</DialogTitle>
            <DialogDescription>
              Generates an atomic 16:9 widescreen ECMA-376 OOXML deck with native editable tables
              and high-DPI figures on WSL/Linux storage.
            </DialogDescription>
          </DialogHeader>

          <div
            style={{
              display: "flex",
              flexDirection: "column",
              gap: "var(--fm-space-3)",
              paddingBlock: "var(--fm-space-2)",
            }}
          >
            <div className="fm-magtex-field-row">
              <label htmlFor="magtex-pptx-filename">Output filename (.pptx)</label>
              <input
                id="magtex-pptx-filename"
                type="text"
                className="fm-magtex-input"
                style={{ minInlineSize: "260px" }}
                value={reportConfig.outputFilename}
                onChange={(e) =>
                  magneticTexturesStore.patchReportConfig({ outputFilename: e.target.value })
                }
              />
            </div>

            <div>
              <span
                style={{
                  display: "block",
                  marginBlockEnd: "var(--fm-space-1-5)",
                  fontWeight: "var(--fm-font-weight-semibold)",
                }}
              >
                Slide Theme
              </span>
              <div className="fm-magtex-choice-grid" role="radiogroup" aria-label="PPTX slide theme">
                <label className="fm-magtex-choice-card">
                  <input
                    type="radio"
                    name="magtex-pptx-theme"
                    checked={reportConfig.theme === "publication_light"}
                    onChange={() =>
                      magneticTexturesStore.patchReportConfig({ theme: "publication_light" })
                    }
                  />
                  <span style={{ fontWeight: "var(--fm-font-weight-semibold)" }}>
                    Publication Light (Default)
                  </span>
                  <span className="fm-magtex-card__subtitle">
                    High-contrast Catppuccin Latte palette for journals, seminars, and print.
                  </span>
                </label>

                <label className="fm-magtex-choice-card">
                  <input
                    type="radio"
                    name="magtex-pptx-theme"
                    checked={reportConfig.theme === "presentation_dark"}
                    onChange={() =>
                      magneticTexturesStore.patchReportConfig({ theme: "presentation_dark" })
                    }
                  />
                  <span style={{ fontWeight: "var(--fm-font-weight-semibold)" }}>
                    Presentation Dark
                  </span>
                  <span className="fm-magtex-card__subtitle">
                    Control Room Catppuccin Mocha dark scientific theme for dark-room talks.
                  </span>
                </label>
              </div>
            </div>

            <div>
              <span
                style={{
                  display: "block",
                  marginBlockEnd: "var(--fm-space-1-5)",
                  fontWeight: "var(--fm-font-weight-semibold)",
                }}
              >
                Included Slide Sections ({reportConfig.includeSections.length} /{" "}
                {ALL_PPTX_SECTIONS.length})
              </span>
              <div
                style={{
                  display: "flex",
                  flexDirection: "column",
                  gap: "var(--fm-space-1-5)",
                  maxBlockSize: "210px",
                  overflow: "auto",
                }}
              >
                {ALL_PPTX_SECTIONS.map((sec) => (
                  <label key={sec.id} className="fm-magtex-choice-card">
                    <input
                      type="checkbox"
                      checked={reportConfig.includeSections.includes(sec.id)}
                      onChange={() => toggleSection(sec.id)}
                    />
                    <span style={{ fontWeight: "var(--fm-font-weight-semibold)" }}>
                      {sec.slideLabel} · {sec.title}
                    </span>
                    <span className="fm-magtex-card__subtitle">{sec.description}</span>
                  </label>
                ))}
              </div>
            </div>

            <div className="fm-magtex-field-row">
              <label style={{ display: "inline-flex", alignItems: "center", gap: "var(--fm-space-1-5)" }}>
                <input
                  type="checkbox"
                  checked={reportConfig.attachUiCapture}
                  onChange={(e) =>
                    magneticTexturesStore.patchReportConfig({ attachUiCapture: e.target.checked })
                  }
                />
                <span>
                  Attach live Canvas2D viewport capture (<span className="fm-magtex-mono">ui_capture</span>{" "}
                  badged separately from canonical <span className="fm-magtex-mono">data_render</span>)
                </span>
              </label>

              <label style={{ display: "inline-flex", alignItems: "center", gap: "var(--fm-space-1-5)" }}>
                <input
                  type="checkbox"
                  checked={reportConfig.overwrite}
                  onChange={(e) =>
                    magneticTexturesStore.patchReportConfig({ overwrite: e.target.checked })
                  }
                />
                <span>Overwrite existing</span>
              </label>
            </div>

            {reportConfig.exportError ? (
              <p style={{ margin: 0, color: "var(--fm-danger-text)" }} role="alert">
                {reportConfig.exportError}
              </p>
            ) : null}
          </div>

          <DialogFooter>
            <button
              type="button"
              className="fm-magtex-btn"
              onClick={() => magneticTexturesStore.patchReportConfig({ dialogOpen: false })}
            >
              Close
            </button>
            <button
              type="button"
              className="fm-magtex-btn fm-magtex-btn--primary"
              disabled={reportConfig.exporting}
              data-testid="magtex-confirm-export-pptx-btn"
              onClick={() => {
                void handleExecuteExport();
              }}
            >
              <Presentation size={12} />
              {reportConfig.exporting ? "Generating OOXML…" : "Generate Verified .pptx"}
            </button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </div>
  );
}
