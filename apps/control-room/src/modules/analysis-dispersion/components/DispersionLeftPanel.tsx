"use client";

import { useCallback, useContext, useEffect, useState, useSyncExternalStore, type JSX } from "react";

import { KernelContext } from "@/kernel/KernelContext";
import {
  useAnalysisContextSelector,
  useAnalysisContextStore,
  useDerivedDatasetRegistry,
  type AnalyzeModulePanelProps,
} from "@/kernel/analysis";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";
import { Switch } from "@/shared/ui/Switch";
import {
  buildFourierDispersionHeatmap,
  formatScientificNumber,
  regimeDisplayLabel,
  resolveDispersionBundle,
  type DispersionUiRegime,
} from "../dispersionModel";
import { dispersionModuleStore, useDispersionSelector } from "../dispersionStore";
import { useDispersionSessionSync } from "../useDispersionSessionSync";

const REGIMES: readonly DispersionUiRegime[] = ["dipolar_de_bv", "exchange_wide", "oop_fvmsw"];

export function DispersionLeftPanel(_props: AnalyzeModulePanelProps): JSX.Element {
  useDispersionSessionSync();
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
  const nativeFourierSpectrum = useDispersionSelector((s) => s.nativeFourierSpectrum);
  const nativeFourierGrid = nativeFourierSpectrum
    ? buildFourierDispersionHeatmap(nativeFourierSpectrum)
    : null;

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
    api: kernelApi,
    sessionScopeKey: activeSessionScopeKey,
  });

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
      <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: "var(--fm-space-2)" }}>
        <strong style={{ fontSize: "var(--fm-font-size-sm)", color: "var(--fm-text-primary)" }}>
          Dispersion Sources
        </strong>
        <Badge
          variant={
            bundle.hasSimulated2DGrid || bundle.hasSimulatedFourierSpectrum
              ? "accent"
              : "warning"
          }
        >
          {bundle.provenanceBadge}
        </Badge>
      </div>

      <p style={{ margin: 0, fontSize: "var(--fm-font-size-xs)", color: "var(--fm-text-muted)" }}>
        {bundle.provenanceSummary}
      </p>

      <div
        style={{
          display: "flex",
          alignItems: "center",
          justifyContent: "space-between",
          padding: "var(--fm-space-2)",
          border: "1px solid var(--fm-border-default)",
          borderRadius: "var(--fm-radius-md)",
          background: "var(--fm-bg-surface)",
        }}
      >
        <span style={{ fontSize: "var(--fm-font-size-xs)", color: "var(--fm-text-secondary)" }}>
          ANALYTIC MODEL Layer
        </span>
        <Switch
          checked={analyticOverlayEnabled}
          onCheckedChange={(checked) => analysisContext.setAnalyticOverlayEnabled(checked)}
          aria-label="Toggle ANALYTIC MODEL dispersion layer"
        />
      </div>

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
        {bundle.availableDerivedDatasets.length === 0 ? (
          nativeFourierSpectrum ? null : (
            <div
              style={{
                padding: "var(--fm-space-2)",
                border: "1px solid var(--fm-border-subtle)",
                borderRadius: "var(--fm-radius-md)",
                fontSize: "var(--fm-font-size-xs)",
                color: "var(--fm-text-muted)",
              }}
            >
              No 2D/1D dispersion datasets registered yet — displaying{" "}
              <strong>{bundle.modelMeta.shortName}</strong> <strong>ANALYTIC MODEL</strong>.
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

      <div style={{ display: "flex", flexDirection: "column", gap: "var(--fm-space-1)" }}>
        <span style={{ fontSize: "var(--fm-font-size-xs)", color: "var(--fm-text-muted)", fontWeight: 600 }}>
          Regime Quick Switch
        </span>
        <div style={{ display: "flex", flexDirection: "column", gap: "var(--fm-space-1)" }}>
          {REGIMES.map((r) => (
            <Button
              key={r}
              size="sm"
              variant={uiRegime === r ? "primary" : "ghost"}
              aria-pressed={uiRegime === r}
              onClick={() => dispersionModuleStore.setUiRegime(r)}
              style={{ justifyContent: "flex-start" }}
            >
              {regimeDisplayLabel(r)}
            </Button>
          ))}
        </div>
      </div>

      <div
        style={{
          display: "grid",
          gap: "var(--fm-space-1)",
          padding: "var(--fm-space-2)",
          border: "1px solid var(--fm-border-subtle)",
          borderRadius: "var(--fm-radius-md)",
          fontSize: "var(--fm-font-size-xs)",
          fontVariantNumeric: "tabular-nums",
          color: "var(--fm-text-secondary)",
        }}
      >
        <div style={{ fontWeight: 600, color: "var(--fm-text-primary)" }}>
          {bundle.modelMeta.shortName} ({bundle.modelMeta.year})
        </div>
        <div>
          Kittel <em style={{ fontFamily: "var(--fm-font-symbol)" }}>f</em>(0):{" "}
          {formatScientificNumber(bundle.fKittelGHz, 2, "GHz")}
        </div>
        <div>
          Slice <em style={{ fontFamily: "var(--fm-font-symbol)" }}>f</em>₀:{" "}
          {formatScientificNumber(bundle.defaultF0GHz, 2, "GHz")}
        </div>
        {bundle.safEquilibrium ? (
          <div>
            SAF: {bundle.safEquilibrium.stateLabel} (φ₁=
            {formatScientificNumber(bundle.safEquilibrium.phi1Deg, 0, "°")}, φ₂=
            {formatScientificNumber(bundle.safEquilibrium.phi2Deg, 0, "°")})
          </div>
        ) : (
          <div>
            Tilt <em style={{ fontFamily: "var(--fm-font-symbol)" }}>θ</em>_M:{" "}
            {formatScientificNumber(bundle.equilibrium.thetaMDeg, 1, "°")} · μ₀M_eff:{" "}
            {formatScientificNumber(bundle.equilibrium.mu0Meff_T * 1e3, 0, "mT")}
          </div>
        )}
        <div>
          Caustics:{" "}
          {bundle.caustics.meanConeHalfAngleDeg != null
            ? `±${formatScientificNumber(bundle.caustics.meanConeHalfAngleDeg, 1, "°")}`
            : "Isotropic"}
        </div>
      </div>
    </div>
  );
}
