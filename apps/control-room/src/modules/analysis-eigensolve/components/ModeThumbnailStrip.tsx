"use client";

import { useContext, useEffect, useRef, useState, type JSX } from "react";

import { KernelContext } from "@/kernel/KernelContext";
import { analysisContextStore } from "@/kernel/analysis";
import { resolveScientificChartPalette } from "@/shared/charts/ScientificEChart";
import { useThemeRevision } from "@/shared/charts/useThemeRevision";
import { formatModeWavevectorBadge } from "@/shared/domain/analysis/eigenWavevector";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";
import { SegmentedControl } from "@/shared/ui/SegmentedControl";
import {
  getEigenmodeListFocusIndex,
  getEigenmodePageWindow,
} from "../eigensolveModeListNavigation";
import {
  buildModeThumbnailPixels,
  formatEigenNumber,
  selectEigenModeIntoContext,
  type EigenModeEntry,
  type EigenModeSortKey,
} from "../eigensolveModel";
import { eigensolveModuleStore, useEigensolveSelector } from "../eigensolveStore";

export interface ModeThumbnailStripProps {
  readonly modes: readonly EigenModeEntry[];
  readonly selectedModeId: string | null;
  readonly ownerScopeKey?: string | null;
  readonly isMultiK?: boolean;
}

const SORT_OPTIONS: readonly { label: string; value: EigenModeSortKey }[] = [
  { label: "f", value: "frequency" },
  { label: "k", value: "wavevector" },
  { label: "η_ν", value: "eta" },
  { label: "V_eff/V", value: "veff" },
  { label: "α_eff", value: "alpha_eff" },
];

function ModeMiniCanvas({ mode }: { readonly mode: EigenModeEntry }): JSX.Element {
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const themeRevision = useThemeRevision();

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const ctx = canvas.getContext("2d");
    if (!ctx) return;

    const cssW = 72;
    const cssH = 54;
    const dpr = typeof window !== "undefined" ? Math.min(2, window.devicePixelRatio || 1) : 1;
    const backingW = Math.round(cssW * dpr);
    const backingH = Math.round(cssH * dpr);
    if (canvas.width !== backingW || canvas.height !== backingH) {
      canvas.width = backingW;
      canvas.height = backingH;
    }
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);

    const palette = resolveScientificChartPalette(canvas);
    ctx.fillStyle = palette.background;
    ctx.fillRect(0, 0, cssW, cssH);

    if (mode.thumbnailGrid && typeof document !== "undefined") {
      const pixels = buildModeThumbnailPixels(mode.thumbnailGrid);
      const offscreen = document.createElement("canvas");
      offscreen.width = pixels.width;
      offscreen.height = pixels.height;
      const octx = offscreen.getContext("2d");
      if (octx) {
        const img = octx.createImageData(pixels.width, pixels.height);
        img.data.set(pixels.rgba);
        octx.putImageData(img, 0, 0);
        ctx.imageSmoothingEnabled = true;
        ctx.drawImage(offscreen, 0, 0, cssW, cssH);
      }
      return;
    }

    // Crisp schematic badge indicator when spatial vector has not yet been streamed
    ctx.strokeStyle = palette.borderControl;
    ctx.lineWidth = 1;
    ctx.strokeRect(4, 4, cssW - 8, cssH - 8);
    ctx.fillStyle = palette.textMuted;
    ctx.font = `10px ${palette.monoFontFamily}`;
    ctx.textAlign = "center";
    ctx.fillText(`ν=${mode.modeIndex}`, cssW * 0.5, cssH * 0.5 + 3);
  }, [mode.modeIndex, mode.thumbnailGrid, themeRevision]);

  return (
    <canvas
      ref={canvasRef}
      width={72}
      height={54}
      style={{
        width: 72,
        height: 54,
        borderRadius: "var(--fm-radius-sm)",
        border: "1px solid var(--fm-border-subtle)",
        display: "block",
      }}
      aria-hidden="true"
    />
  );
}

/**
 * Sortable (`f | eta_nu | V_eff/V | alpha_eff`) Visual Mode Thumbnail Strip.
 * Clicking any mode card loads it into `analysisContextStore.setActiveResultFieldRef(...)`.
 */
export function ModeThumbnailStrip({
  modes,
  selectedModeId,
  ownerScopeKey = null,
  isMultiK = false,
}: ModeThumbnailStripProps): JSX.Element {
  const kernel = useContext(KernelContext);
  const analysisContext = kernel?.analysisContext ?? analysisContextStore;
  const sortBy = useEigensolveSelector((s) => s.sortBy);
  const detectedMultiK =
    isMultiK ||
    new Set(modes.map((m) => m.sampleId ?? `sample-${m.sampleIndex ?? 0}`)).size > 1;
  const [requestedPage, setRequestedPage] = useState(0);
  const [rovingModeId, setRovingModeId] = useState<string | null>(null);
  const [pendingFocusModeId, setPendingFocusModeId] = useState<string | null>(null);
  const modeButtonRefs = useRef(new Map<string, HTMLButtonElement>());
  const lastPagedSelectionId = useRef<string | null>(null);
  const pageWindow = getEigenmodePageWindow(modes.length, requestedPage, 40);
  const pageModes = modes.slice(pageWindow.start, pageWindow.end);
  const rovingFocusModeId = pageModes.some((mode) => mode.id === rovingModeId)
    ? rovingModeId
    : pageModes.find((mode) => mode.id === selectedModeId)?.id ?? pageModes[0]?.id ?? null;

  useEffect(() => {
    if (lastPagedSelectionId.current === selectedModeId) return;
    lastPagedSelectionId.current = selectedModeId;
    const selectedIndex = modes.findIndex((mode) => mode.id === selectedModeId);
    if (selectedIndex >= 0) setRequestedPage(Math.floor(selectedIndex / 40));
  }, [modes, selectedModeId]);

  useEffect(() => {
    if (!pendingFocusModeId) return;
    modeButtonRefs.current.get(pendingFocusModeId)?.focus();
    setPendingFocusModeId(null);
  }, [pageWindow.pageIndex, pendingFocusModeId]);

  return (
    <section
      className="fm-analysis-plots__panel"
      aria-label="Eigenmode Visual Thumbnail Strip"
      style={{ display: "flex", flexDirection: "column", minInlineSize: 0 }}
    >
      <header className="fm-analysis-plots__header">
        <div style={{ display: "flex", alignItems: "center", gap: "var(--fm-space-2)", minInlineSize: 0 }}>
          <h3>Visual Mode Thumbnail Strip</h3>
          <Badge variant="secondary">{modes.length} modes</Badge>
        </div>

        <div style={{ display: "flex", alignItems: "center", gap: "var(--fm-space-2)" }}>
          <span style={{ fontSize: "var(--fm-font-size-xs)", color: "var(--fm-text-muted)" }}>
            Sort by:
          </span>
          <SegmentedControl
            aria-label="Sort eigenmodes"
            options={SORT_OPTIONS}
            value={sortBy}
            onValueChange={(next) => eigensolveModuleStore.patchState({ sortBy: next })}
          />
        </div>
      </header>

      <div
        role="group"
        aria-label="Eigenmodes"
        style={{
          display: "flex",
          gap: "var(--fm-space-2)",
          padding: "var(--fm-space-3)",
          overflowX: "auto",
          scrollbarGutter: "stable",
          overscrollBehavior: "contain",
          minInlineSize: 0,
        }}
      >
        {modes.length === 0 ? (
          <div style={{ fontSize: "var(--fm-font-size-xs)", color: "var(--fm-text-muted)" }}>
            No eigenmode spectrum loaded yet. Open an eigensolve stage or saved FEM/FDM eigenmode run to inspect mode thumbnails.
          </div>
        ) : (
          pageModes.map((mode, pageIndex) => {
            const isSelected = mode.id === selectedModeId;
            const kCompact = formatModeWavevectorBadge({
              kVectorRadPerM: mode.kVectorRadPerM,
              sampleLabel: mode.sampleLabel,
              fourierPeak: mode.fourierPeak,
              isMultiK: detectedMultiK,
              compact: true,
            });
            return (
              <button
                key={mode.id}
                type="button"
                ref={(element) => {
                  if (element) modeButtonRefs.current.set(mode.id, element);
                  else modeButtonRefs.current.delete(mode.id);
                }}
                tabIndex={mode.id === rovingFocusModeId ? 0 : -1}
                aria-pressed={isSelected}
                aria-label={`${mode.label}, ${formatEigenNumber(mode.frequencyGHz, 2, "GHz")}`}
                onKeyDown={(event) => {
                  const nextIndex = getEigenmodeListFocusIndex(
                    pageWindow.start + pageIndex,
                    modes.length,
                    event.key,
                  );
                  if (nextIndex === null) return;
                  event.preventDefault();
                  const nextMode = modes[nextIndex];
                  if (!nextMode) return;
                  setRovingModeId(nextMode.id);
                  const nextPage = Math.floor(nextIndex / 40);
                  if (nextPage === pageWindow.pageIndex) {
                    modeButtonRefs.current.get(nextMode.id)?.focus();
                  } else {
                    setPendingFocusModeId(nextMode.id);
                    setRequestedPage(nextPage);
                  }
                }}
                onClick={() => {
                  setRovingModeId(mode.id);
                  eigensolveModuleStore.setSelectedModeForOwner(ownerScopeKey, mode.id);
                  selectEigenModeIntoContext(mode, analysisContext);
                }}
                style={{
                  display: "flex",
                  flexDirection: "column",
                  alignItems: "center",
                  gap: 4,
                  minWidth: 108,
                  padding: "var(--fm-space-2)",
                  borderRadius: "var(--fm-radius-md)",
                  border: isSelected
                    ? "1px solid var(--fm-analyze-accent, var(--fm-chart-mauve))"
                    : "1px solid var(--fm-border-default)",
                  background: isSelected ? "var(--fm-bg-selected)" : "var(--fm-bg-panel)",
                  color: "var(--fm-text-primary)",
                  cursor: "pointer",
                  fontVariantNumeric: "tabular-nums",
                  textAlign: "center",
                  flexShrink: 0,
                }}
              >
                <ModeMiniCanvas mode={mode} />
                <span
                  style={{
                    fontSize: "var(--fm-font-size-xs)",
                    fontWeight: 600,
                    maxWidth: 96,
                    overflow: "hidden",
                    textOverflow: "ellipsis",
                    whiteSpace: "nowrap",
                  }}
                >
                  {mode.label}
                </span>
                <span style={{ fontSize: 11, color: "var(--fm-text-secondary)" }}>
                  {formatEigenNumber(mode.frequencyGHz, 2, "GHz")}
                </span>
                {kCompact ? (
                  <span
                    data-slot="thumbnail-k-label"
                    style={{
                      fontSize: 10,
                      color: "var(--fm-analyze-accent, var(--fm-accent))",
                      maxWidth: 98,
                      overflow: "hidden",
                      textOverflow: "ellipsis",
                      whiteSpace: "nowrap",
                    }}
                  >
                    {kCompact}
                  </span>
                ) : null}
                <span style={{ fontSize: 10, color: "var(--fm-text-muted)" }}>
                  {Number.isFinite(mode.eta) || Number.isFinite(mode.veffRatio)
                    ? `η=${formatEigenNumber(mode.eta, 2)} · V=${formatEigenNumber(mode.veffRatio, 2)}`
                    : mode.componentParticipation
                      ? `my ${(mode.componentParticipation.y * 100).toFixed(0)}% · mz ${(mode.componentParticipation.z * 100).toFixed(0)}%`
                      : mode.hasSpatialVector
                        ? "2D/3D ready"
                        : "spectrum only"}
                </span>
              </button>
            );
          })
        )}
      </div>
      {pageWindow.pageCount > 1 ? (
        <div
          aria-label="Thumbnail pages"
          style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}
        >
          <Button
            size="sm"
            variant="ghost"
            aria-label="Previous thumbnail page"
            disabled={pageWindow.pageIndex === 0}
            onClick={() => setRequestedPage(pageWindow.pageIndex - 1)}
          >
            Previous
          </Button>
          <span role="status" style={{ fontSize: "var(--fm-font-size-xs)", color: "var(--fm-text-muted)" }}>
            Modes {pageWindow.start + 1}–{pageWindow.end} of {modes.length}
          </span>
          <Button
            size="sm"
            variant="ghost"
            aria-label="Next thumbnail page"
            disabled={pageWindow.pageIndex >= pageWindow.pageCount - 1}
            onClick={() => setRequestedPage(pageWindow.pageIndex + 1)}
          >
            Next
          </Button>
        </div>
      ) : null}
    </section>
  );
}
