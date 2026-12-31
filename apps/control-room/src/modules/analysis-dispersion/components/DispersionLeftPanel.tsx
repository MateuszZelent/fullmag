"use client";

import { useCallback, useContext, useEffect, useMemo, useState, useSyncExternalStore, type JSX } from "react";

import { KernelContext } from "@/kernel/KernelContext";
import {
  AnalyzeCalculationRunsShelf,
  findCatalogRunForSource,
  useAnalysisContextSelector,
  useAnalysisContextStore,
  useAnalysisRunCatalogSelector,
  useDerivedDatasetRegistry,
  type AnalyzeModulePanelProps,
} from "@/kernel/analysis";
import { deriveModalPublicationUiState, isModalCatalogRun } from "@/modules/inspector/public";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";
import {
  getDefaultFourierDispersionHeatmap,
  resolveDispersionBundle,
} from "../dispersionModel";
import { useDispersionSelector } from "../dispersionStore";
import { useBlochJobSummary } from "../useFdmBloch";
import { useScopedDispersionSpectra } from "../useDispersionSessionSync";

export function DispersionLeftPanel(_props: AnalyzeModulePanelProps): JSX.Element {
  const bloch = useBlochJobSummary();
  if (bloch.job) {
    return (
      <div className="fm-bloch fm-bloch__content">
        <div className="fm-bloch__line">
          <strong>Dispersion</strong>
          <Badge variant="accent">FDM Bloch</Badge>
        </div>
        <span className="fm-bloch__note">{bloch.request?.path ?? bloch.job.job_id}</span>
        {bloch.bands ? (
          <>
            <strong>{bloch.bands.samples.map((sample) => sample.label).filter(Boolean).join(" – ")}</strong>
            <span>{bloch.bands.modes.length} modes · {bloch.bands.samples.length} k-points</span>
            <span>{bloch.bands.fMinGHz.toFixed(5)} – {bloch.bands.fMaxGHz.toFixed(5)} GHz</span>
          </>
        ) : <span>{bloch.job.message}</span>}
        <AnalyzeCalculationRunsShelf moduleId="analysis.dispersion" syncCatalog={false} title="Other dispersion runs" />
      </div>
    );
  }
  return <DispersionSourcePanel />;
}

function DispersionSourcePanel(): JSX.Element {
  const kernel = useContext(KernelContext);
  const kernelApi = kernel?.api;
  const analysisContext = useAnalysisContextStore();
  const derivedRegistry = useDerivedDatasetRegistry();
  const activeSource = useAnalysisContextSelector((s) => s.activeSource);
  const activeDerivedDatasetId = useAnalysisContextSelector((s) => s.activeDerivedDatasetId);
  const analyticOverlayEnabled = useAnalysisContextSelector((s) => s.analyticOverlayEnabled);
  const activeSessionScopeKey = useSyncExternalStore(
    useCallback(
      (cb) =>
        kernelApi?.subscribeSessionScope
          ? kernelApi.subscribeSessionScope(() => cb())
          : () => {},
      [kernelApi],
    ),
    useCallback(() => kernelApi?.getSessionScopeKey?.() ?? null, [kernelApi]),
    useCallback(() => null, []),
  );
  const [, setRegistryRev] = useState(0);

  useEffect(() => derivedRegistry.subscribe(() => setRegistryRev((n) => n + 1)), [derivedRegistry]);

  const uiRegime = useDispersionSelector((s) => s.uiRegime);
  const material = useDispersionSelector((s) => s.material);
  const showPssw = useDispersionSelector((s) => s.showPssw);
  const f0GHz = useDispersionSelector((s) => s.f0GHz);
  const pathKind = useDispersionSelector((s) => s.pathKind);
  const angleDeg = useDispersionSelector((s) => s.angleDeg);
  const { nativeFourierSpectrum, nativeBlochDispersion } = useScopedDispersionSpectra();
  const nativeFourierGrid = useMemo(
    () => nativeFourierSpectrum ? getDefaultFourierDispersionHeatmap(nativeFourierSpectrum) : null,
    [nativeFourierSpectrum],
  );
  const nativeBlochPoints = nativeBlochDispersion
    ? nativeBlochDispersion.modes.map((m) => ({
        kCoordRadPerUm: m.kCoordRadPerUm,
        kxRadPerUm: m.kVectorRadPerM[0] * 1e-6,
        kzRadPerUm: m.kVectorRadPerM[2] * 1e-6,
        kyRadPerUm: m.kVectorRadPerM[1] * 1e-6,
        freqGHz: m.frequencyGHz,
        intensity: 1,
      }))
    : undefined;

  const bundle = resolveDispersionBundle({
    activeSource,
    activeDerivedDatasetId,
    registry: derivedRegistry,
    material,
    uiRegime,
    analyticOverlayEnabled,
    showPssw,
    f0GHz,
    pathKind,
    angleDeg,
    surfaceGridSize: 20,
    ifcGridSize: 24,
    nativeFourierHeatmap: nativeFourierGrid?.heatmap1D ?? null,
    nativeFourierPoints: nativeFourierGrid?.simulated1DPoints,
    nativeFourierModeCount: nativeFourierSpectrum?.modes.length ?? null,
    nativeBlochPoints,
    nativeBlochModeCount: nativeBlochDispersion?.modes.length ?? null,
    nativeBlochKPointCount: nativeBlochDispersion?.samples.length ?? null,
    api: kernelApi,
    sessionScopeKey: activeSessionScopeKey,
  });

  const activeCatalogRun = useAnalysisRunCatalogSelector((s) =>
    findCatalogRunForSource(s.runs, activeSource, s),
  );
  const modalCatalogRun = isModalCatalogRun(activeCatalogRun) ? activeCatalogRun : null;
  const publicationUiState = deriveModalPublicationUiState(
    modalCatalogRun,
    nativeFourierSpectrum ? nativeFourierSpectrum.modes.length : (modalCatalogRun?.mode_count ?? 0),
  );
  const analyticBadgeOverride =
    publicationUiState === "publication_failed" && bundle.isAnalyticModel
      ? "ANALYTIC MODEL (no published simulation modes)"
      : null;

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
      <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: "var(--fm-space-2)", flexWrap: "wrap" }}>
        <strong style={{ fontSize: "var(--fm-font-size-sm)", color: "var(--fm-text-primary)" }}>
          Dispersion
        </strong>
        <Badge
          variant={
            bundle.hasSimulated2DGrid ||
            bundle.hasSimulatedFourierSpectrum ||
            nativeBlochDispersion != null
              ? "accent"
              : "warning"
          }
        >
          {analyticBadgeOverride ?? bundle.provenanceBadge}
        </Badge>
      </div>

      <AnalyzeCalculationRunsShelf
        moduleId="analysis.dispersion"
        syncCatalog={false}
        title="Dispersion Runs"
      />

      <p style={{ margin: 0, fontSize: "var(--fm-font-size-xs)", color: "var(--fm-text-muted)" }}>
        {bundle.provenanceSummary}
      </p>

      <div style={{ display: "flex", flexDirection: "column", gap: "var(--fm-space-1)" }}>
        <span style={{ fontSize: "var(--fm-font-size-xs)", color: "var(--fm-text-muted)", fontWeight: 600 }}>
          Derived &amp; Simulated Datasets
        </span>
        {nativeFourierSpectrum ? (
          <div
            style={{
              display: "flex",
              flexDirection: "column",
              gap: 2,
              padding: "var(--fm-space-2)",
              border: "1px solid var(--fm-accent)",
              borderRadius: "var(--fm-radius-md)",
              background: "var(--fm-bg-surface)",
              fontSize: "var(--fm-font-size-xs)",
            }}
          >
            <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: "var(--fm-space-1)" }}>
              <strong style={{ color: "var(--fm-text-primary)" }}>FEM Fourier I(k, f)</strong>
              <Badge variant="accent">{nativeFourierSpectrum.modes.length} modes</Badge>
            </div>
            <span style={{ color: "var(--fm-text-muted)" }}>
              Simulated eigenmodes · {nativeFourierSpectrum.weighting} · {nativeFourierSpectrum.kVectorsRadPerM.length} k-pts
            </span>
          </div>
        ) : null}
        {nativeBlochDispersion ? (
          <div
            style={{
              display: "flex",
              flexDirection: "column",
              gap: 2,
              padding: "var(--fm-space-2)",
              border: "1px solid var(--fm-accent)",
              borderRadius: "var(--fm-radius-md)",
              background: "var(--fm-bg-surface)",
              fontSize: "var(--fm-font-size-xs)",
            }}
          >
            <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: "var(--fm-space-1)" }}>
              <strong style={{ color: "var(--fm-text-primary)" }}>FEM Bloch f(k)</strong>
              <Badge variant="accent">{nativeBlochDispersion.modes.length} modes</Badge>
            </div>
            <span style={{ color: "var(--fm-text-muted)" }}>
              Bloch / Floquet KPath · {nativeBlochDispersion.samples.length} k-pts · {nativeBlochDispersion.branchCount > 0 ? `${nativeBlochDispersion.branchCount} tracked branches` : "Untracked points"}
            </span>
          </div>
        ) : null}
        {bundle.availableDerivedDatasets.length === 0 ? (
          nativeFourierSpectrum || nativeBlochDispersion ? null : (
            <div
              style={{
                padding: "var(--fm-space-2)",
                border: "1px solid var(--fm-border-subtle)",
                borderRadius: "var(--fm-radius-md)",
                fontSize: "var(--fm-font-size-xs)",
                color: "var(--fm-text-muted)",
              }}
            >
              {bundle.analyticVisible
                ? `No loaded simulation dispersion. Showing ${bundle.modelMeta.shortName} reference.`
                : "No loaded simulation dispersion."}
            </div>
          )
        ) : (
          bundle.availableDerivedDatasets.map((ds) => {
            const selected = bundle.activeDerivedDataset?.id === ds.id;
            return (
              <Button
                key={ds.id}
                size="sm"
                variant={selected ? "primary" : "secondary"}
                aria-pressed={selected}
                onClick={() => analysisContext.setActiveDerivedDatasetId(ds.id)}
                style={{ justifyContent: "space-between", width: "100%" }}
              >
                <span style={{ overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
                  {ds.label}
                </span>
                <Badge variant="secondary">{ds.datasetKind}</Badge>
              </Button>
            );
          })
        )}
      </div>
    </div>
  );
}
