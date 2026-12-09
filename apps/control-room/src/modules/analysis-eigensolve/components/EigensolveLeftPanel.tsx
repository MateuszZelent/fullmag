"use client";

import { useContext, useEffect, useRef, useState, type JSX } from "react";

import { KernelContext } from "@/kernel/KernelContext";
import {
  AnalyzeCalculationRunsShelf,
  useAnalysisContextSelector,
  useAnalysisContextStore,
  useDerivedDatasetRegistry,
  type AnalyzeModulePanelProps,
} from "@/kernel/analysis";
import {
  formatModeWavevectorBadge,
} from "@/shared/domain/analysis/eigenWavevector";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";
import { SegmentedControl } from "@/shared/ui/SegmentedControl";
import { eigensolveBulkModeLoader } from "../bulkModeLoader";
import {
  getEigenmodeListFocusIndex,
  getEigenmodePageWindow,
} from "../eigensolveModeListNavigation";
import {
  formatEigenNumber,
  resolveEigensolveBundle,
  selectEigenModeIntoContext,
  type EigenModeSortKey,
} from "../eigensolveModel";
import {
  eigensolveModuleStore,
  resolveEigensolveSelectionForOwner,
  resolveEigensolveSourceKeys,
  useEigensolveApiScope,
  useEigensolveSelector,
} from "../eigensolveStore";

const SORT_OPTIONS: readonly { label: string; accessibleLabel: string; value: EigenModeSortKey }[] = [
  { label: "f", accessibleLabel: "Sort by frequency f", value: "frequency" },
  { label: "k", accessibleLabel: "Sort by wavevector k", value: "wavevector" },
  { label: "η", accessibleLabel: "Sort by source-reported modal weight eta", value: "eta" },
  { label: "Vₑ", accessibleLabel: "Sort by effective mode volume ratio V_eff/V", value: "veff" },
  { label: "αₑ", accessibleLabel: "Sort by effective damping alpha_eff", value: "alpha_eff" },
];

const SORT_STATUS_LABELS: Readonly<Record<EigenModeSortKey, string>> = {
  frequency: "frequency, low to high",
  wavevector: "wavevector k, low to high",
  eta: "RF coupling efficiency, high to low",
  veff: "effective mode volume, low to high",
  alpha_eff: "effective damping, low to high",
};

export function EigensolveLeftPanel(_props: AnalyzeModulePanelProps): JSX.Element {
  const kernel = useContext(KernelContext);
  const kernelApi = kernel?.api;
  const analysisContext = useAnalysisContextStore();
  const derivedRegistry = useDerivedDatasetRegistry();
  const activeSource = useAnalysisContextSelector((s) => s.activeSource);
  const activeDerivedDatasetId = useAnalysisContextSelector((s) => s.activeDerivedDatasetId);
  const activeResultFieldRef = useAnalysisContextSelector((s) => s.activeResultFieldRef);
  const focusDatasetId = useAnalysisContextSelector((s) => s.focus?.datasetId ?? null);
  const focusStageId = useAnalysisContextSelector((s) => s.focus?.stageId ?? null);
  const { activeSessionId, activeSessionScopeKey } = useEigensolveApiScope(kernelApi);
  const [, setRev] = useState(0);
  const [rovingModeId, setRovingModeId] = useState<string | null>(null);
  const [requestedModePage, setRequestedModePage] = useState(0);
  const [pendingFocusModeId, setPendingFocusModeId] = useState<string | null>(null);
  const modeButtonRefs = useRef(new Map<string, HTMLButtonElement>());
  const lastPagedSelectionId = useRef<string | null>(null);

  useEffect(() => {
    const unsubReg = derivedRegistry.subscribe(() => setRev((n) => n + 1));
    const unsubLru = eigensolveBulkModeLoader.subscribe(() => setRev((n) => n + 1));
    return () => {
      unsubReg();
      unsubLru();
    };
  }, [derivedRegistry]);

  const sortBy = useEigensolveSelector((s) => s.sortBy);
  const kSampleFilter = useEigensolveSelector((s) => s.kSampleFilter);
  const selectionOwnerKey = useEigensolveSelector((s) => s.selectionOwnerKey);
  const rawSelectedModeId = useEigensolveSelector((s) => s.selectedModeId);
  const rawComparePairIds = useEigensolveSelector((s) => s.comparePairIds);
  const allowClientStiffnessEstimate = useEigensolveSelector((s) => s.allowClientStiffnessEstimate);
  const material = useEigensolveSelector((s) => s.material);
  const nativeModes = useEigensolveSelector((s) => s.nativeModes);

  const { pinnedSourceId: scopedSourceKey } = resolveEigensolveSourceKeys({
    activeSourceId: activeSource?.id ?? null,
    api: kernelApi,
    activeSessionId,
    activeSessionScopeKey,
    focusDatasetId,
    focusStageId,
  });
  const { selectedModeId } = resolveEigensolveSelectionForOwner(
    {
      selectionOwnerKey,
      selectedModeId: rawSelectedModeId,
      comparePairIds: rawComparePairIds,
    },
    scopedSourceKey,
  );
  const scopedNativeModes =
    scopedSourceKey && nativeModes.sourceId === scopedSourceKey ? nativeModes.modes : undefined;
  const nativeStatus =
    scopedSourceKey && nativeModes.sourceId === scopedSourceKey ? nativeModes.status : "idle";
  const nativeError =
    scopedSourceKey && nativeModes.sourceId === scopedSourceKey ? nativeModes.error : null;

  const fallbackActiveRef =
    activeResultFieldRef &&
    activeResultFieldRef.sourceKind === "eigen-mode" &&
    (!activeSource || activeResultFieldRef.sourceId === activeSource.id)
      ? activeResultFieldRef
      : null;

  const bundle = resolveEigensolveBundle({
    activeSource,
    activeDerivedDatasetId,
    registry: derivedRegistry,
    loader: eigensolveBulkModeLoader,
    sortBy,
    selectedModeId,
    allowClientStiffnessEstimate,
    material,
    fallbackActiveRef,
    api: kernelApi,
    ...(activeSessionScopeKey ? { cacheScope: { sessionScopeKey: activeSessionScopeKey } } : {}),
    ...(scopedNativeModes && scopedNativeModes.length > 0
      ? { explicitModes: scopedNativeModes }
      : {}),
  });

  const isMultiK = bundle.spectrumContext.kind === "dispersion";
  const kPoints = bundle.spectrumContext.kPoints;
  const activeKSampleFilter =
    isMultiK && kSampleFilter && kPoints.some((pt) => pt.sampleId === kSampleFilter)
      ? kSampleFilter
      : null;
  const visibleModes = activeKSampleFilter
    ? bundle.sortedModes.filter(
        (m) => (m.sampleId ?? `sample-${m.sampleIndex ?? 0}`) === activeKSampleFilter,
      )
    : bundle.sortedModes;
  const modePage = getEigenmodePageWindow(visibleModes.length, requestedModePage, 100);
  const pageModes = visibleModes.slice(modePage.start, modePage.end);
  const rovingFocusModeId = pageModes.some((mode) => mode.id === rovingModeId)
    ? rovingModeId
    : pageModes.find((mode) => mode.id === selectedModeId)?.id ?? pageModes[0]?.id ?? null;
  const activeKPointLabel = activeKSampleFilter
    ? kPoints.find((pt) => pt.sampleId === activeKSampleFilter)?.label ?? null
    : null;
  const sortAnnouncement =
    visibleModes.length > 0
      ? `Sorted by ${SORT_STATUS_LABELS[sortBy]}${activeKPointLabel ? `, filtered to ${activeKPointLabel}` : ""}, ${visibleModes.length} modes`
      : "";

  useEffect(() => {
    if (lastPagedSelectionId.current === selectedModeId) return;
    lastPagedSelectionId.current = selectedModeId;
    const selectedIndex = visibleModes.findIndex((mode) => mode.id === selectedModeId);
    if (selectedIndex >= 0) setRequestedModePage(Math.floor(selectedIndex / 100));
  }, [selectedModeId, visibleModes]);

  useEffect(() => {
    if (!pendingFocusModeId) return;
    modeButtonRefs.current.get(pendingFocusModeId)?.focus();
    setPendingFocusModeId(null);
  }, [modePage.pageIndex, pendingFocusModeId]);

  return (
    <div
      style={{
        display: "flex",
        flexDirection: "column",
        gap: "var(--fm-space-3)",
        padding: "var(--fm-space-3)",
        minInlineSize: 0,
        scrollbarGutter: "stable",
        overscrollBehavior: "contain",
      }}
    >
      <AnalyzeCalculationRunsShelf
        moduleId="analysis.eigensolve"
        syncCatalog={false}
        title="Eigensolve Runs"
      />

      <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
        <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 6 }}>
          <strong style={{ fontSize: "var(--fm-font-size-sm)" }}>Eigenmode Spectrum</strong>
          <Badge variant="secondary">
            {activeKSampleFilter
              ? `${visibleModes.length}/${bundle.sortedModes.length}`
              : bundle.sortedModes.length}
          </Badge>
        </div>
        {bundle.sortedModes.length > 0 && (
          <div style={{ display: "flex", alignItems: "center", flexWrap: "wrap", gap: 4 }}>
            <Badge
              variant={
                bundle.spectrumContext.kind === "k0_fmr" ||
                bundle.spectrumContext.kind === "dispersion"
                  ? "accent"
                  : "secondary"
              }
            >
              {bundle.spectrumContext.shortBadge}
            </Badge>
            {bundle.spectrumContext.externalFieldMT != null && (
              <Badge variant="secondary">
                B₀ {formatEigenNumber(bundle.spectrumContext.externalFieldMT, 0, "mT")}
              </Badge>
            )}
          </div>
        )}
      </div>

      <SegmentedControl
        aria-label="Sort mode list"
        options={SORT_OPTIONS}
        value={sortBy}
        onValueChange={(next) => eigensolveModuleStore.patchState({ sortBy: next })}
      />

      {isMultiK && kPoints.length > 1 ? (
        <label
          style={{
            display: "flex",
            flexDirection: "column",
            gap: 4,
            fontSize: "var(--fm-font-size-xs)",
            color: "var(--fm-text-muted)",
          }}
        >
          <span>Wavevector k filter</span>
          <select
            aria-label="Filter eigenmodes by wavevector k"
            value={activeKSampleFilter ?? ""}
            onChange={(e) => {
              const nextVal = e.target.value;
              eigensolveModuleStore.patchState({ kSampleFilter: nextVal || null });
            }}
            style={{
              width: "100%",
              minBlockSize: 28,
              padding: "2px 8px",
              borderRadius: "var(--fm-radius-sm)",
              border: "1px solid var(--fm-border-default)",
              background: "var(--fm-bg-field, var(--fm-bg-surface))",
              color: "var(--fm-text-primary)",
              fontSize: "var(--fm-font-size-xs)",
              fontVariantNumeric: "tabular-nums",
            }}
          >
            <option value="">All k-points ({kPoints.length})</option>
            {kPoints.map((pt) => (
              <option key={pt.sampleId} value={pt.sampleId}>
                {pt.label}
              </option>
            ))}
          </select>
        </label>
      ) : null}

      <p
        role="status"
        style={{
          position: "absolute",
          width: 1,
          height: 1,
          overflow: "hidden",
          clipPath: "inset(50%)",
          whiteSpace: "nowrap",
          margin: 0,
        }}
      >
        {sortAnnouncement}
      </p>

      {nativeStatus === "loading" && (scopedNativeModes?.length ?? 0) > 0 ? (
        <p role="status" style={{ margin: 0, fontSize: "var(--fm-font-size-xs)" }}>
          Refreshing mode data; the previous complete list remains available.
        </p>
      ) : null}
      {nativeStatus === "error" && nativeError && (scopedNativeModes?.length ?? 0) > 0 ? (
        <p
          role="alert"
          style={{ margin: 0, fontSize: "var(--fm-font-size-xs)", color: "var(--fm-danger-text)" }}
        >
          Mode data refresh failed; showing the previous complete list. {nativeError}
        </p>
      ) : null}

      <div
        role="group"
        aria-label="Eigenmode list"
        aria-busy={nativeStatus === "loading"}
        style={{ display: "flex", flexDirection: "column", gap: 4, fontVariantNumeric: "tabular-nums" }}
      >
        {visibleModes.length === 0 ? (
          <p
            style={{
              margin: 0,
              fontSize: "var(--fm-font-size-xs)",
              color: nativeStatus === "error" ? "var(--fm-danger-text)" : "var(--fm-text-muted)",
            }}
          >
            {nativeStatus === "loading"
              ? "Loading eigenmode spectrum…"
              : nativeStatus === "error" && nativeError
                ? `Failed to load eigenmodes: ${nativeError}`
                : activeKSampleFilter
                  ? "No modes at the selected wavevector k."
                  : "No eigenmode dataset loaded for the current source."}
          </p>
        ) : (
          pageModes.map((mode, pageIndex) => {
            const active = bundle.selectedMode?.id === mode.id;
            const kCompact = bundle.spectrumContext.hasWavevectorData
              ? formatModeWavevectorBadge({
                  kVectorRadPerM: mode.kVectorRadPerM,
                  sampleLabel: mode.sampleLabel,
                  fourierPeak: mode.fourierPeak,
                  isMultiK,
                  compact: true,
                })
              : null;
            const kFull = bundle.spectrumContext.hasWavevectorData
              ? formatModeWavevectorBadge({
                  kVectorRadPerM: mode.kVectorRadPerM,
                  sampleLabel: mode.sampleLabel,
                  fourierPeak: mode.fourierPeak,
                  isMultiK,
                  compact: false,
                  includeK0Context: true,
                })
              : null;
            return (
              <Button
                key={mode.id}
                ref={(element) => {
                  if (element) modeButtonRefs.current.set(mode.id, element);
                  else modeButtonRefs.current.delete(mode.id);
                }}
                size="sm"
                variant={active ? "primary" : "ghost"}
                tabIndex={mode.id === rovingFocusModeId ? 0 : -1}
                aria-pressed={active}
                title={kFull ? `${mode.label} · ${formatEigenNumber(mode.frequencyGHz, 3, "GHz")} · ${kFull}` : undefined}
                onKeyDown={(event) => {
                  const nextIndex = getEigenmodeListFocusIndex(
                    modePage.start + pageIndex,
                    visibleModes.length,
                    event.key,
                  );
                  if (nextIndex === null) return;
                  event.preventDefault();
                  const nextMode = visibleModes[nextIndex];
                  if (!nextMode) return;
                  setRovingModeId(nextMode.id);
                  const nextPage = Math.floor(nextIndex / 100);
                  if (nextPage === modePage.pageIndex) {
                    modeButtonRefs.current.get(nextMode.id)?.focus();
                  } else {
                    setPendingFocusModeId(nextMode.id);
                    setRequestedModePage(nextPage);
                  }
                }}
                onClick={() => {
                  setRovingModeId(mode.id);
                  eigensolveModuleStore.setSelectedModeForOwner(scopedSourceKey, mode.id);
                  selectEigenModeIntoContext(mode, analysisContext);
                }}
                style={{ justifyContent: "space-between", width: "100%", fontSize: "var(--fm-font-size-xs)", gap: 6 }}
              >
                <span
                  style={{
                    display: "inline-flex",
                    alignItems: "center",
                    gap: 4,
                    minWidth: 0,
                    overflow: "hidden",
                  }}
                >
                  <span style={{ overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
                    {mode.label}
                  </span>
                  {mode.hasSpatialVector ? (
                    <Badge variant="accent">3D</Badge>
                  ) : null}
                </span>
                <span
                  style={{
                    display: "inline-flex",
                    alignItems: "center",
                    gap: 6,
                    flexShrink: 0,
                  }}
                >
                  {kCompact ? (
                    <span
                      data-slot="mode-k-tag"
                      style={{
                        fontSize: 10,
                        color: active ? "inherit" : "var(--fm-text-muted)",
                        opacity: active ? 0.9 : 1,
                        whiteSpace: "nowrap",
                      }}
                    >
                      {kCompact}
                    </span>
                  ) : null}
                  <span>{formatEigenNumber(mode.frequencyGHz, 2, "GHz")}</span>
                </span>
              </Button>
            );
          })
        )}
      </div>
      {modePage.pageCount > 1 ? (
        <div
          aria-label="Eigenmode list pages"
          style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}
        >
          <Button
            size="sm"
            variant="ghost"
            aria-label="Previous eigenmode page"
            disabled={modePage.pageIndex === 0}
            onClick={() => setRequestedModePage(modePage.pageIndex - 1)}
          >
            Previous
          </Button>
          <span role="status" style={{ fontSize: "var(--fm-font-size-xs)", color: "var(--fm-text-muted)" }}>
            Modes {modePage.start + 1}–{modePage.end} of {visibleModes.length}
          </span>
          <Button
            size="sm"
            variant="ghost"
            aria-label="Next eigenmode page"
            disabled={modePage.pageIndex >= modePage.pageCount - 1}
            onClick={() => setRequestedModePage(modePage.pageIndex + 1)}
          >
            Next
          </Button>
        </div>
      ) : null}
    </div>
  );
}
