"use client";

import { useEffect, useId, useMemo, useRef, useState, type JSX } from "react";
import { Box, Camera, Film } from "lucide-react";

import { Button } from "@/shared/ui/Button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/shared/ui/Dialog";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/shared/ui/Tabs";

import {
  PLOT_ANIMATION_FORMAT_OPTIONS,
  resolveAnimationFilename,
  type PlotAnimationDurationSeconds,
  type PlotAnimationExportOptions,
  type PlotAnimationFormat,
  type PlotAnimationFps,
  type PlotAnimationProgress,
  type PlotAnimationScale,
} from "./animationExport";
import type { Export3DFormat } from "./export3dTypes";
import {
  PLOT_EXPORT_3D_FORMAT_OPTIONS,
  resolvePlotPngFilename,
  sanitizeExportFilenameStem,
  type PlotExportMode,
  type PlotPngBackground,
  type PlotPngExportOptions,
  type PlotPngScale,
} from "./plot3dExportHelpers";

export interface Plot3DExportToggleConfig {
  readonly id: string;
  readonly label: string;
  readonly labelForVtk?: string;
  readonly description?: string;
  readonly descriptionForVtk?: string;
  readonly defaultChecked: boolean;
  readonly disabled?: boolean;
  readonly hideForFormats?: readonly Export3DFormat[];
}

export interface Plot3DModelExportActionRequest {
  readonly format: Export3DFormat;
  readonly filename: string;
  readonly coordinateMode: string;
  readonly toggles: Readonly<Record<string, boolean>>;
  readonly signal: AbortSignal;
}

export interface Plot3DExportDialogModel3DConfig {
  readonly summaryBadges?: readonly { readonly label: string; readonly accent?: boolean }[];
  readonly summaryMeta?: string;
  readonly warnings?: readonly string[];
  readonly coordinateModeOptions?: readonly { readonly value: string; readonly label: string }[];
  readonly defaultCoordinateMode?: (format: Export3DFormat) => string;
  readonly toggles?: readonly Plot3DExportToggleConfig[];
  readonly disabledReason?: string | null;
  readonly onExport3D: (request: Plot3DModelExportActionRequest) => Promise<void>;
}

export interface Plot3DExportDialogPngConfig {
  readonly annotationsLabel?: string;
  readonly annotationsDescription?: string;
  readonly orientationGizmoLabel?: string;
  readonly orientationGizmoDescription?: string;
  readonly showAlignToAxis?: boolean;
  readonly defaultScale?: PlotPngScale;
  readonly defaultBackground?: PlotPngBackground;
  readonly disabledReason?: string | null;
  readonly onExportPng: (options: PlotPngExportOptions) => Promise<void>;
}

export interface Plot3DExportDialogAnimationConfig {
  readonly summaryMeta?: string;
  readonly defaultFormat?: PlotAnimationFormat;
  readonly defaultScale?: PlotAnimationScale;
  readonly annotationsLabel?: string;
  readonly supportsPhaseIndicator?: boolean;
  readonly supportsAnimatedGlbHint?: boolean;
  readonly disabledReason?: string | null;
  readonly onExportAnimation: (options: PlotAnimationExportOptions) => Promise<void>;
}

export interface Plot3DExportDialogProps {
  readonly open: boolean;
  readonly onOpenChange: (open: boolean) => void;
  readonly initialMode?: PlotExportMode;
  readonly title: string;
  readonly description: string;
  readonly suggestedFilenameStem: string;
  readonly pngConfig: Plot3DExportDialogPngConfig;
  readonly animationConfig?: Plot3DExportDialogAnimationConfig | null;
  readonly model3DConfig?: Plot3DExportDialogModel3DConfig | null;
}

/**
 * Shared multi-mode (2D PNG + MP4/GIF animation + 3D model GLB/glTF/VTK) export dialog
 * for Analyze Studio 3D and 2D plots, matching the 3D Visualization (`Viewport3DExportPanel`) workflow.
 */
export function Plot3DExportDialog({
  open,
  onOpenChange,
  initialMode = "png",
  title,
  description,
  suggestedFilenameStem,
  pngConfig,
  animationConfig = null,
  model3DConfig = null,
}: Plot3DExportDialogProps): JSX.Element {
  const idPrefix = useId();
  const hasAnimation = Boolean(animationConfig);
  const has3D = Boolean(model3DConfig);
  const hasTabs = hasAnimation || has3D;

  const resolveInitialMode = (): PlotExportMode => {
    if (initialMode === "animation" && hasAnimation) return "animation";
    if (initialMode === "3d" && has3D) return "3d";
    return "png";
  };

  const [mode, setMode] = useState<PlotExportMode>(resolveInitialMode);
  const [pngBackground, setPngBackground] = useState<PlotPngBackground>(
    pngConfig.defaultBackground ?? "view",
  );
  const [pngScale, setPngScale] = useState<PlotPngScale>(
    pngConfig.defaultScale ?? 2,
  );
  const [pngAnnotations, setPngAnnotations] = useState(true);
  const [pngGizmo, setPngGizmo] = useState(true);
  const [pngAlignToAxis, setPngAlignToAxis] = useState(false);

  const [animFormat, setAnimFormat] = useState<PlotAnimationFormat>(
    animationConfig?.defaultFormat ?? "mp4",
  );
  const [animFpsOverride, setAnimFpsOverride] = useState<PlotAnimationFps | null>(null);
  const [animDuration, setAnimDuration] = useState<PlotAnimationDurationSeconds>(3);
  const [animScale, setAnimScale] = useState<PlotAnimationScale>(
    animationConfig?.defaultScale ?? 1,
  );
  const [animAnnotations, setAnimAnnotations] = useState(true);
  const [animPhaseIndicator, setAnimPhaseIndicator] = useState(true);
  const [animProgress, setAnimProgress] = useState<PlotAnimationProgress | null>(null);

  const [format3D, setFormat3D] = useState<Export3DFormat>("glb");
  const [coordinateModeOverride, setCoordinateModeOverride] = useState<string | null>(null);
  const [customFilename, setCustomFilename] = useState<string | null>(null);
  const [toggleOverrides, setToggleOverrides] = useState<Record<string, boolean>>({});

  const [exporting, setExporting] = useState(false);
  const [errorMessage, setErrorMessage] = useState<string | null>(null);
  const abortRef = useRef<AbortController | null>(null);

  useEffect(() => {
    return () => {
      const controller = abortRef.current;
      abortRef.current = null;
      controller?.abort();
    };
  }, []);

  const activeMode: PlotExportMode =
    mode === "animation" && hasAnimation
      ? "animation"
      : mode === "3d" && has3D
        ? "3d"
        : "png";
  const isVtk = format3D === "vtu" || format3D === "vtu_zip";
  const filenameStem = customFilename ?? suggestedFilenameStem;
  const animFps: PlotAnimationFps = animFpsOverride ?? (animFormat === "gif" ? 15 : 24);

  const effectiveCoordinateMode = useMemo(() => {
    if (coordinateModeOverride !== null) return coordinateModeOverride;
    if (model3DConfig?.defaultCoordinateMode) {
      return model3DConfig.defaultCoordinateMode(format3D);
    }
    return model3DConfig?.coordinateModeOptions?.[0]?.value ?? "normalized";
  }, [coordinateModeOverride, format3D, model3DConfig]);

  const effectiveToggles = useMemo(() => {
    const map: Record<string, boolean> = {};
    for (const toggle of model3DConfig?.toggles ?? []) {
      map[toggle.id] = toggleOverrides[toggle.id] ?? toggle.defaultChecked;
    }
    return map;
  }, [model3DConfig?.toggles, toggleOverrides]);

  const handleCloseOrCancel = () => {
    if (exporting && abortRef.current) {
      abortRef.current.abort();
      return;
    }
    onOpenChange(false);
  };

  const handleRunPngExport = async () => {
    if (exporting || pngConfig.disabledReason) return;
    setErrorMessage(null);
    setExporting(true);
    try {
      await pngConfig.onExportPng({
        background: pngBackground,
        scale: pngScale,
        annotations: pngAnnotations,
        orientationGizmo: pngGizmo,
        alignToAxis: pngAlignToAxis,
        filename: resolvePlotPngFilename(filenameStem, suggestedFilenameStem),
      });
      onOpenChange(false);
    } catch (cause) {
      setErrorMessage(
        cause instanceof Error ? cause.message : "Could not export plot as PNG.",
      );
    } finally {
      setExporting(false);
    }
  };

  const handleRun3DExport = async () => {
    if (!model3DConfig || exporting || model3DConfig.disabledReason) return;
    const controller = new AbortController();
    abortRef.current = controller;
    setErrorMessage(null);
    setExporting(true);
    try {
      const stem = sanitizeExportFilenameStem(filenameStem, suggestedFilenameStem);
      await model3DConfig.onExport3D({
        format: format3D,
        filename: stem,
        coordinateMode: effectiveCoordinateMode,
        toggles: effectiveToggles,
        signal: controller.signal,
      });
      if (!controller.signal.aborted) {
        onOpenChange(false);
      }
    } catch (cause) {
      if (!controller.signal.aborted) {
        setErrorMessage(
          cause instanceof Error ? cause.message : "Could not export 3D model.",
        );
      }
    } finally {
      if (abortRef.current === controller) {
        abortRef.current = null;
        setExporting(false);
      }
    }
  };

  const handleRunAnimationExport = async () => {
    if (!animationConfig || exporting || animationConfig.disabledReason) return;
    const controller = new AbortController();
    abortRef.current = controller;
    setErrorMessage(null);
    setAnimProgress(null);
    setExporting(true);
    try {
      await animationConfig.onExportAnimation({
        format: animFormat,
        fps: animFps,
        durationSeconds: animDuration,
        scale: animScale,
        includeAnnotations: animAnnotations,
        includePhaseIndicator:
          animationConfig.supportsPhaseIndicator !== false && animPhaseIndicator,
        filename: resolveAnimationFilename(filenameStem, animFormat, suggestedFilenameStem),
        signal: controller.signal,
        onProgress: (progress) => {
          if (!controller.signal.aborted) {
            setAnimProgress(progress);
          }
        },
      });
      if (!controller.signal.aborted) {
        onOpenChange(false);
      }
    } catch (cause) {
      if (!controller.signal.aborted) {
        setErrorMessage(
          cause instanceof Error
            ? cause.message
            : `Could not export ${animFormat.toUpperCase()} animation.`,
        );
      }
    } finally {
      if (abortRef.current === controller) {
        abortRef.current = null;
        setExporting(false);
        setAnimProgress(null);
      }
    }
  };

  const pngHelpId = `${idPrefix}-png-help`;
  const pngDisabled = exporting || Boolean(pngConfig.disabledReason);
  const animationDisabled = exporting || Boolean(animationConfig?.disabledReason);
  const model3DDisabled = exporting || Boolean(model3DConfig?.disabledReason);
  const animTotalFrames = animFps * animDuration;

  const progressPercent =
    animProgress && animProgress.totalFrames > 0
      ? Math.min(
          100,
          Math.round((animProgress.frameIndex / animProgress.totalFrames) * 100),
        )
      : 0;

  return (
    <Dialog open={open} onOpenChange={(next) => { if (!exporting) onOpenChange(next); }}>
      <DialogContent className="fm-export-3d-dialog">
        <DialogHeader>
          <DialogTitle>{title}</DialogTitle>
          <DialogDescription>{description}</DialogDescription>
        </DialogHeader>

        <div className="fm-export-3d-dialog__body">
          {hasTabs ? (
            <Tabs
              value={activeMode}
              onValueChange={(next) => {
                if (next === "png" || next === "animation" || next === "3d") {
                  setErrorMessage(null);
                  setMode(next);
                }
              }}
            >
              <TabsList aria-label="Export format mode" presentation="segmented">
                <TabsTrigger value="png">
                  <Camera aria-hidden="true" size={13} />
                  <span>PNG (2D)</span>
                </TabsTrigger>
                {hasAnimation ? (
                  <TabsTrigger value="animation">
                    <Film aria-hidden="true" size={13} />
                    <span>Animation</span>
                  </TabsTrigger>
                ) : null}
                {has3D ? (
                  <TabsTrigger value="3d">
                    <Box aria-hidden="true" size={13} />
                    <span>3D model</span>
                  </TabsTrigger>
                ) : null}
              </TabsList>

              <TabsContent value="png">
                <PngExportFormSection
                  disabled={pngDisabled}
                  filenameStem={filenameStem}
                  helpId={pngHelpId}
                  idPrefix={idPrefix}
                  onFilenameChange={setCustomFilename}
                  pngAlignToAxis={pngAlignToAxis}
                  pngAnnotations={pngAnnotations}
                  pngBackground={pngBackground}
                  pngConfig={pngConfig}
                  pngGizmo={pngGizmo}
                  pngScale={pngScale}
                  setPngAlignToAxis={setPngAlignToAxis}
                  setPngAnnotations={setPngAnnotations}
                  setPngBackground={setPngBackground}
                  setPngGizmo={setPngGizmo}
                  setPngScale={setPngScale}
                />
              </TabsContent>

              {hasAnimation && animationConfig ? (
                <TabsContent value="animation">
                  <AnimationExportFormSection
                    animAnnotations={animAnnotations}
                    animDuration={animDuration}
                    animFormat={animFormat}
                    animFps={animFps}
                    animPhaseIndicator={animPhaseIndicator}
                    animProgress={animProgress}
                    animScale={animScale}
                    animationConfig={animationConfig}
                    disabled={animationDisabled}
                    exporting={exporting}
                    filenameStem={filenameStem}
                    idPrefix={idPrefix}
                    onFilenameChange={setCustomFilename}
                    progressPercent={progressPercent}
                    setAnimAnnotations={setAnimAnnotations}
                    setAnimDuration={setAnimDuration}
                    setAnimFormat={setAnimFormat}
                    setAnimFps={setAnimFpsOverride}
                    setAnimPhaseIndicator={setAnimPhaseIndicator}
                    setAnimScale={setAnimScale}
                  />
                </TabsContent>
              ) : null}

              {has3D && model3DConfig ? (
                <TabsContent value="3d">
                  <Model3DExportFormSection
                    coordinateMode={effectiveCoordinateMode}
                    disabled={model3DDisabled}
                    filenameStem={filenameStem}
                    format={format3D}
                    idPrefix={idPrefix}
                    isVtk={isVtk}
                    model3DConfig={model3DConfig}
                    onCoordinateModeChange={setCoordinateModeOverride}
                    onFilenameChange={setCustomFilename}
                    onFormatChange={(nextFormat) => {
                      setFormat3D(nextFormat);
                      setCoordinateModeOverride(null);
                    }}
                    onToggleChange={(id, checked) =>
                      setToggleOverrides((prev) => ({ ...prev, [id]: checked }))
                    }
                    toggles={effectiveToggles}
                  />
                </TabsContent>
              ) : null}
            </Tabs>
          ) : (
            <PngExportFormSection
              disabled={pngDisabled}
              filenameStem={filenameStem}
              helpId={pngHelpId}
              idPrefix={idPrefix}
              onFilenameChange={setCustomFilename}
              pngAlignToAxis={pngAlignToAxis}
              pngAnnotations={pngAnnotations}
              pngBackground={pngBackground}
              pngConfig={pngConfig}
              pngGizmo={pngGizmo}
              pngScale={pngScale}
              setPngAlignToAxis={setPngAlignToAxis}
              setPngAnnotations={setPngAnnotations}
              setPngBackground={setPngBackground}
              setPngGizmo={setPngGizmo}
              setPngScale={setPngScale}
            />
          )}

          {errorMessage ? (
            <p className="fm-export-3d-dialog__error" role="alert">
              {errorMessage}
            </p>
          ) : null}
        </div>

        <DialogFooter className="fm-export-3d-dialog__footer">
          <span className="fm-export-3d-dialog__footer-status" role="status">
            {exporting
              ? activeMode === "png"
                ? "Rendering PNG…"
                : activeMode === "animation"
                  ? animProgress
                    ? animProgress.stage === "encoding"
                      ? `Encoding ${animFormat.toUpperCase()}…`
                      : `Frame ${animProgress.frameIndex} / ${animProgress.totalFrames}…`
                    : `Preparing ${animFormat.toUpperCase()}…`
                  : `Exporting ${format3D.toUpperCase()}…`
              : activeMode === "png"
                ? `${pngScale}× · ${pngBackground === "transparent" ? "Transparent" : "Match viewport"}`
                : activeMode === "animation"
                  ? `${animFormat.toUpperCase()} · ${animFps} fps · ${animDuration}s (${animTotalFrames} frames)`
                  : `3D model · ${format3D.toUpperCase()}`}
          </span>
          <div className="fm-export-3d-dialog__footer-actions">
            <Button onClick={handleCloseOrCancel} type="button" variant="secondary">
              {exporting ? "Cancel" : "Close"}
            </Button>
            {activeMode === "png" ? (
              <Button
                disabled={pngDisabled}
                onClick={() => void handleRunPngExport()}
                type="button"
                variant="primary"
              >
                {exporting ? "Exporting…" : "Export PNG"}
              </Button>
            ) : activeMode === "animation" ? (
              <Button
                disabled={animationDisabled}
                onClick={() => void handleRunAnimationExport()}
                type="button"
                variant="primary"
              >
                {exporting ? "Exporting…" : `Export ${animFormat.toUpperCase()}`}
              </Button>
            ) : (
              <Button
                disabled={model3DDisabled}
                onClick={() => void handleRun3DExport()}
                type="button"
                variant="primary"
              >
                {exporting ? "Exporting…" : "Export 3D"}
              </Button>
            )}
          </div>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

interface PngExportFormSectionProps {
  readonly idPrefix: string;
  readonly helpId: string;
  readonly disabled: boolean;
  readonly pngConfig: Plot3DExportDialogPngConfig;
  readonly pngBackground: PlotPngBackground;
  readonly setPngBackground: (v: PlotPngBackground) => void;
  readonly pngScale: PlotPngScale;
  readonly setPngScale: (v: PlotPngScale) => void;
  readonly pngAnnotations: boolean;
  readonly setPngAnnotations: (v: boolean) => void;
  readonly pngGizmo: boolean;
  readonly setPngGizmo: (v: boolean) => void;
  readonly pngAlignToAxis: boolean;
  readonly setPngAlignToAxis: (v: boolean) => void;
  readonly filenameStem: string;
  readonly onFilenameChange: (v: string) => void;
}

function PngExportFormSection({
  idPrefix,
  helpId,
  disabled,
  pngConfig,
  pngBackground,
  setPngBackground,
  pngScale,
  setPngScale,
  pngAnnotations,
  setPngAnnotations,
  pngGizmo,
  setPngGizmo,
  pngAlignToAxis,
  setPngAlignToAxis,
  filenameStem,
  onFilenameChange,
}: PngExportFormSectionProps): JSX.Element {
  const bgId = `${idPrefix}-png-bg`;
  const scaleId = `${idPrefix}-png-scale`;
  const fileId = `${idPrefix}-png-file`;

  return (
    <div className="fm-export-3d-dialog__section" style={{ marginTop: "var(--fm-space-2)" }}>
      <h4 className="fm-export-3d-dialog__section-title">PNG export</h4>
      <div className="fm-export-3d-dialog__grid">
        <div className="fm-export-3d-dialog__field">
          <label className="fm-export-3d-dialog__label" htmlFor={bgId}>
            PNG background
          </label>
          <select
            className="fm-export-3d-dialog__input"
            disabled={disabled}
            id={bgId}
            onChange={(e) => setPngBackground(e.currentTarget.value as PlotPngBackground)}
            value={pngBackground}
          >
            <option value="view">Match viewport</option>
            <option value="transparent">Transparent</option>
          </select>
        </div>

        <div className="fm-export-3d-dialog__field">
          <label className="fm-export-3d-dialog__label" htmlFor={scaleId}>
            PNG resolution
          </label>
          <select
            aria-describedby={helpId}
            className="fm-export-3d-dialog__input"
            disabled={disabled}
            id={scaleId}
            onChange={(e) => setPngScale(Number(e.currentTarget.value) as PlotPngScale)}
            value={String(pngScale)}
          >
            <option value="1">1× viewport</option>
            <option value="2">2× viewport</option>
            <option value="4">4× viewport</option>
          </select>
        </div>

        <div className="fm-export-3d-dialog__field fm-export-3d-dialog__field--full">
          <label className="fm-export-3d-dialog__label" htmlFor={fileId}>
            File name
          </label>
          <input
            className="fm-export-3d-dialog__input"
            disabled={disabled}
            id={fileId}
            onChange={(e) => onFilenameChange(e.currentTarget.value)}
            type="text"
            value={filenameStem}
          />
        </div>
      </div>

      <p className="fm-export-3d-dialog__hint" id={helpId}>
        PNG is rendered at the selected resolution from the active view. Large captures may need a lower scale on this device.
      </p>

      <div className="fm-export-3d-dialog__checkbox-grid">
        <label className="fm-export-3d-dialog__checkbox-row">
          <input
            checked={pngAnnotations}
            className="fm-export-3d-dialog__checkbox"
            disabled={disabled}
            onChange={(e) => setPngAnnotations(e.currentTarget.checked)}
            type="checkbox"
          />
          <span>{pngConfig.annotationsLabel ?? "Include annotations"}</span>
        </label>

        {pngConfig.orientationGizmoLabel ? (
          <label className="fm-export-3d-dialog__checkbox-row">
            <input
              checked={pngGizmo}
              className="fm-export-3d-dialog__checkbox"
              disabled={disabled}
              onChange={(e) => setPngGizmo(e.currentTarget.checked)}
              type="checkbox"
            />
            <span>{pngConfig.orientationGizmoLabel}</span>
          </label>
        ) : null}

        {pngConfig.showAlignToAxis ? (
          <label className="fm-export-3d-dialog__checkbox-row">
            <input
              checked={pngAlignToAxis}
              className="fm-export-3d-dialog__checkbox"
              disabled={disabled}
              onChange={(e) => setPngAlignToAxis(e.currentTarget.checked)}
              type="checkbox"
            />
            <span>Center and align to axis</span>
          </label>
        ) : null}
      </div>

      {pngConfig.disabledReason ? (
        <p className="fm-export-3d-dialog__hint" role="status">
          {pngConfig.disabledReason}
        </p>
      ) : null}
    </div>
  );
}

interface Model3DExportFormSectionProps {
  readonly idPrefix: string;
  readonly disabled: boolean;
  readonly model3DConfig: Plot3DExportDialogModel3DConfig;
  readonly format: Export3DFormat;
  readonly isVtk: boolean;
  readonly onFormatChange: (format: Export3DFormat) => void;
  readonly coordinateMode: string;
  readonly onCoordinateModeChange: (value: string) => void;
  readonly filenameStem: string;
  readonly onFilenameChange: (value: string) => void;
  readonly toggles: Readonly<Record<string, boolean>>;
  readonly onToggleChange: (id: string, checked: boolean) => void;
}

function Model3DExportFormSection({
  idPrefix,
  disabled,
  model3DConfig,
  format,
  isVtk,
  onFormatChange,
  coordinateMode,
  onCoordinateModeChange,
  filenameStem,
  onFilenameChange,
  toggles,
  onToggleChange,
}: Model3DExportFormSectionProps): JSX.Element {
  const formatId = `${idPrefix}-3d-format`;
  const fileId = `${idPrefix}-3d-file`;
  const coordId = `${idPrefix}-3d-coord`;

  const visibleToggles = (model3DConfig.toggles ?? []).filter(
    (t) => !t.hideForFormats || !t.hideForFormats.includes(format),
  );

  return (
    <div style={{ display: "grid", gap: "var(--fm-space-3)", marginTop: "var(--fm-space-2)" }}>
      {(model3DConfig.summaryBadges?.length || model3DConfig.summaryMeta) ? (
        <div className="fm-export-3d-dialog__summary">
          {model3DConfig.summaryBadges?.length ? (
            <div className="fm-export-3d-dialog__badges">
              {model3DConfig.summaryBadges.map((badge) => (
                <span
                  className={
                    badge.accent
                      ? "fm-export-3d-dialog__badge fm-export-3d-dialog__badge--accent"
                      : "fm-export-3d-dialog__badge"
                  }
                  key={badge.label}
                >
                  {badge.label}
                </span>
              ))}
            </div>
          ) : null}
          {model3DConfig.summaryMeta ? (
            <span className="fm-export-3d-dialog__meta">{model3DConfig.summaryMeta}</span>
          ) : null}
        </div>
      ) : null}

      <div className="fm-export-3d-dialog__section">
        <h4 className="fm-export-3d-dialog__section-title">3D model export</h4>
        <div className="fm-export-3d-dialog__grid">
          <div className="fm-export-3d-dialog__field">
            <label className="fm-export-3d-dialog__label" htmlFor={formatId}>
              Format
            </label>
            <select
              className="fm-export-3d-dialog__input"
              disabled={disabled}
              id={formatId}
              onChange={(e) => onFormatChange(e.currentTarget.value as Export3DFormat)}
              value={format}
            >
              {PLOT_EXPORT_3D_FORMAT_OPTIONS.map(([value, label]) => (
                <option key={value} value={value}>
                  {label}
                </option>
              ))}
            </select>
          </div>

          <div className="fm-export-3d-dialog__field">
            <label className="fm-export-3d-dialog__label" htmlFor={fileId}>
              File name
            </label>
            <input
              className="fm-export-3d-dialog__input"
              disabled={disabled}
              id={fileId}
              onChange={(e) => onFilenameChange(e.currentTarget.value)}
              type="text"
              value={filenameStem}
            />
          </div>

          {model3DConfig.coordinateModeOptions?.length ? (
            <div className="fm-export-3d-dialog__field fm-export-3d-dialog__field--full">
              <label className="fm-export-3d-dialog__label" htmlFor={coordId}>
                Coordinates
              </label>
              <select
                className="fm-export-3d-dialog__input"
                disabled={disabled}
                id={coordId}
                onChange={(e) => onCoordinateModeChange(e.currentTarget.value)}
                value={coordinateMode}
              >
                {model3DConfig.coordinateModeOptions.map((opt) => (
                  <option key={opt.value} value={opt.value}>
                    {opt.label}
                  </option>
                ))}
              </select>
            </div>
          ) : null}
        </div>

        {visibleToggles.length > 0 ? (
          <div className="fm-export-3d-dialog__checkbox-grid">
            {visibleToggles.map((toggle) => {
              const rowDisabled = disabled || Boolean(toggle.disabled);
              const labelText =
                isVtk && toggle.labelForVtk ? toggle.labelForVtk : toggle.label;
              return (
                <label
                  className={
                    rowDisabled
                      ? "fm-export-3d-dialog__checkbox-row fm-export-3d-dialog__checkbox-row--disabled"
                      : "fm-export-3d-dialog__checkbox-row"
                  }
                  key={toggle.id}
                  title={
                    isVtk && toggle.descriptionForVtk
                      ? toggle.descriptionForVtk
                      : toggle.description
                  }
                >
                  <input
                    checked={Boolean(toggles[toggle.id]) && !toggle.disabled}
                    className="fm-export-3d-dialog__checkbox"
                    disabled={rowDisabled}
                    onChange={(e) => onToggleChange(toggle.id, e.currentTarget.checked)}
                    type="checkbox"
                  />
                  <span>{labelText}</span>
                </label>
              );
            })}
          </div>
        ) : null}

        {model3DConfig.disabledReason ? (
          <p className="fm-export-3d-dialog__hint" role="status">
            {model3DConfig.disabledReason}
          </p>
        ) : null}

        {model3DConfig.warnings?.length ? (
          <ul className="fm-export-3d-dialog__warnings">
            {model3DConfig.warnings.map((w) => (
              <li key={w}>{w}</li>
            ))}
          </ul>
        ) : null}
      </div>
    </div>
  );
}

interface AnimationExportFormSectionProps {
  readonly idPrefix: string;
  readonly disabled: boolean;
  readonly exporting: boolean;
  readonly animationConfig: Plot3DExportDialogAnimationConfig;
  readonly animFormat: PlotAnimationFormat;
  readonly setAnimFormat: (v: PlotAnimationFormat) => void;
  readonly animFps: PlotAnimationFps;
  readonly setAnimFps: (v: PlotAnimationFps) => void;
  readonly animDuration: PlotAnimationDurationSeconds;
  readonly setAnimDuration: (v: PlotAnimationDurationSeconds) => void;
  readonly animScale: PlotAnimationScale;
  readonly setAnimScale: (v: PlotAnimationScale) => void;
  readonly animAnnotations: boolean;
  readonly setAnimAnnotations: (v: boolean) => void;
  readonly animPhaseIndicator: boolean;
  readonly setAnimPhaseIndicator: (v: boolean) => void;
  readonly animProgress: PlotAnimationProgress | null;
  readonly progressPercent: number;
  readonly filenameStem: string;
  readonly onFilenameChange: (v: string) => void;
}

function AnimationExportFormSection({
  idPrefix,
  disabled,
  exporting,
  animationConfig,
  animFormat,
  setAnimFormat,
  animFps,
  setAnimFps,
  animDuration,
  setAnimDuration,
  animScale,
  setAnimScale,
  animAnnotations,
  setAnimAnnotations,
  animPhaseIndicator,
  setAnimPhaseIndicator,
  animProgress,
  progressPercent,
  filenameStem,
  onFilenameChange,
}: AnimationExportFormSectionProps): JSX.Element {
  const formatId = `${idPrefix}-anim-format`;
  const fpsId = `${idPrefix}-anim-fps`;
  const durationId = `${idPrefix}-anim-duration`;
  const scaleId = `${idPrefix}-anim-scale`;
  const fileId = `${idPrefix}-anim-file`;
  const totalFrames = animFps * animDuration;

  return (
    <div style={{ display: "grid", gap: "var(--fm-space-3)", marginTop: "var(--fm-space-2)" }}>
      <div className="fm-export-3d-dialog__section">
        <h4 className="fm-export-3d-dialog__section-title">Harmonic animation export</h4>
        {animationConfig.summaryMeta ? (
          <p className="fm-export-3d-dialog__meta">{animationConfig.summaryMeta}</p>
        ) : null}

        <div className="fm-export-3d-dialog__grid">
          <div className="fm-export-3d-dialog__field">
            <label className="fm-export-3d-dialog__label" htmlFor={formatId}>
              Animation format
            </label>
            <select
              className="fm-export-3d-dialog__input"
              disabled={disabled}
              id={formatId}
              onChange={(e) => setAnimFormat(e.currentTarget.value as PlotAnimationFormat)}
              value={animFormat}
            >
              {PLOT_ANIMATION_FORMAT_OPTIONS.map(([value, label]) => (
                <option key={value} value={value}>
                  {label}
                </option>
              ))}
            </select>
          </div>

          <div className="fm-export-3d-dialog__field">
            <label className="fm-export-3d-dialog__label" htmlFor={fpsId}>
              Frame rate
            </label>
            <select
              className="fm-export-3d-dialog__input"
              disabled={disabled}
              id={fpsId}
              onChange={(e) => setAnimFps(Number(e.currentTarget.value) as PlotAnimationFps)}
              value={String(animFps)}
            >
              <option value="15">15 fps (compact)</option>
              <option value="24">24 fps (smooth)</option>
              <option value="30">30 fps (high fluid)</option>
            </select>
          </div>

          <div className="fm-export-3d-dialog__field">
            <label className="fm-export-3d-dialog__label" htmlFor={durationId}>
              Cycle duration (0°→360°)
            </label>
            <select
              className="fm-export-3d-dialog__input"
              disabled={disabled}
              id={durationId}
              onChange={(e) =>
                setAnimDuration(Number(e.currentTarget.value) as PlotAnimationDurationSeconds)
              }
              value={String(animDuration)}
            >
              <option value="2">2 s ({animFps * 2} frames)</option>
              <option value="3">3 s ({animFps * 3} frames)</option>
              <option value="4">4 s ({animFps * 4} frames)</option>
            </select>
          </div>

          <div className="fm-export-3d-dialog__field">
            <label className="fm-export-3d-dialog__label" htmlFor={scaleId}>
              Animation resolution
            </label>
            <select
              className="fm-export-3d-dialog__input"
              disabled={disabled}
              id={scaleId}
              onChange={(e) => setAnimScale(Number(e.currentTarget.value) as PlotAnimationScale)}
              value={String(animScale)}
            >
              <option value="1">1× viewport</option>
              <option value="2">2× HD (capped {animFormat === "gif" ? "1280px" : "1920px"})</option>
            </select>
          </div>

          <div className="fm-export-3d-dialog__field fm-export-3d-dialog__field--full">
            <label className="fm-export-3d-dialog__label" htmlFor={fileId}>
              File name
            </label>
            <input
              className="fm-export-3d-dialog__input"
              disabled={disabled}
              id={fileId}
              onChange={(e) => onFilenameChange(e.currentTarget.value)}
              type="text"
              value={filenameStem}
            />
          </div>
        </div>

        <p className="fm-export-3d-dialog__hint">
          Renders {totalFrames} deterministic phase frames (0° → 360° seamless loop) from the current camera, vectors, and display settings.
          {animationConfig.supportsAnimatedGlbHint
            ? " For an interactive 3D animated model (PowerPoint / Blender), use the 3D model tab → GLB → Animate mode phase."
            : ""}
        </p>

        <div className="fm-export-3d-dialog__checkbox-grid">
          <label className="fm-export-3d-dialog__checkbox-row">
            <input
              checked={animAnnotations}
              className="fm-export-3d-dialog__checkbox"
              disabled={disabled}
              onChange={(e) => setAnimAnnotations(e.currentTarget.checked)}
              type="checkbox"
            />
            <span>{animationConfig.annotationsLabel ?? "Include HUD & color scale legend"}</span>
          </label>

          {animationConfig.supportsPhaseIndicator !== false ? (
            <label className="fm-export-3d-dialog__checkbox-row">
              <input
                checked={animPhaseIndicator}
                className="fm-export-3d-dialog__checkbox"
                disabled={disabled}
                onChange={(e) => setAnimPhaseIndicator(e.currentTarget.checked)}
                type="checkbox"
              />
              <span>Show phase angle indicator (φ)</span>
            </label>
          ) : null}
        </div>

        {exporting ? (
          <div className="fm-export-3d-dialog__progress" role="status">
            <span className="fm-export-3d-dialog__progress-label">
              {animProgress
                ? animProgress.stage === "encoding"
                  ? `Finalizing ${animFormat.toUpperCase()} (${animProgress.totalFrames} frames)…`
                  : `Rendering phase frame ${animProgress.frameIndex} / ${animProgress.totalFrames} (${progressPercent}%)…`
                : `Starting ${animFormat.toUpperCase()} export…`}
            </span>
            <div className="fm-export-3d-dialog__progress-track">
              <div
                className="fm-export-3d-dialog__progress-fill"
                style={{ width: `${Math.max(4, progressPercent)}%` }}
              />
            </div>
          </div>
        ) : null}

        {animationConfig.disabledReason ? (
          <p className="fm-export-3d-dialog__hint" role="status">
            {animationConfig.disabledReason}
          </p>
        ) : null}
      </div>
    </div>
  );
}
