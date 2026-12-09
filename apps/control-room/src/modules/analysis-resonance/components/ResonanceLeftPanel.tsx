"use client";

import { useCallback, useContext, useEffect, useState, useSyncExternalStore, type JSX } from "react";

import { KernelContext } from "@/kernel/KernelContext";
import {
  AnalyzeCalculationRunsShelf,
  useAnalysisContextSelector,
  useAnalysisContextStore,
  useDerivedDatasetRegistry,
  type AnalyzeModulePanelProps,
} from "@/kernel/analysis";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";
import {
  formatResonanceNumber,
  resolveResonanceBundle,
} from "../resonanceModel";
import { resonanceModuleStore, useResonanceSelector } from "../resonanceStore";

export function ResonanceLeftPanel(_props: AnalyzeModulePanelProps): JSX.Element {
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

  const material = useResonanceSelector((s) => s.material);
  const antennaPreset = useResonanceSelector((s) => s.antennaPreset);
  const antennaConfig = useResonanceSelector((s) => s.antennaConfig);
  const useAntennaReweighting = useResonanceSelector((s) => s.useAntennaReweighting);
  const fitModel = useResonanceSelector((s) => s.fitModel);
  const fitChannel = useResonanceSelector((s) => s.fitChannel);
  const cursorWindowGHz = useResonanceSelector((s) => s.cursorWindowGHz);
  const nativeEigenModes = useResonanceSelector((s) => s.nativeEigenModes);
  const scopedNativeModes =
    activeSource && nativeEigenModes.sourceId === activeSource.id && nativeEigenModes.modes.length > 0
      ? nativeEigenModes.modes
      : undefined;

  const bundle = resolveResonanceBundle({
    activeSource,
    activeDerivedDatasetId,
    registry: derivedRegistry,
    material,
    analyticOverlayEnabled,
    antennaPreset,
    antennaConfig,
    useAntennaReweighting,
    fitModel,
    fitChannel,
    cursorWindowGHz,
    api: kernelApi,
    sessionScopeKey: activeSessionScopeKey,
    ...(scopedNativeModes ? { simulatedModes: scopedNativeModes } : {}),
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
        <strong style={{ fontSize: "var(--fm-font-size-sm)" }}>FMR &amp; Sweeps</strong>
        <Badge variant={bundle.isAnalyticSpectrum ? "warning" : "accent"}>
          {bundle.spectrumBadge}
        </Badge>
      </div>

      <AnalyzeCalculationRunsShelf
        moduleId="analysis.resonance"
        title="FMR / Resonance Runs"
      />

      <div style={{ display: "flex", flexDirection: "column", gap: "var(--fm-space-1)" }}>
        <span style={{ fontSize: "var(--fm-font-size-xs)", color: "var(--fm-text-muted)", fontWeight: 600 }}>
          FMR &amp; Folder Sweep Datasets
        </span>
        {bundle.availableDerivedDatasets.length === 0 ? (
          <div
            style={{
              padding: "var(--fm-space-2)",
              border: "1px solid var(--fm-border-subtle)",
              borderRadius: "var(--fm-radius-md)",
              fontSize: "var(--fm-font-size-xs)",
              color: "var(--fm-text-muted)",
            }}
          >
            No FMR or sweep maps registered yet — configure Kittel / Gilbert models in the right inspector.
          </div>
        ) : (
          bundle.availableDerivedDatasets.map((ds) => {
            const active = bundle.activeDerivedDataset?.id === ds.id;
            return (
              <Button
                key={ds.id}
                size="sm"
                variant={active ? "primary" : "secondary"}
                aria-pressed={active}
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
          Coupled Mode Peaks (η_ν)
        </span>
        <div style={{ display: "grid", gap: 4, fontVariantNumeric: "tabular-nums" }}>
          {bundle.antennaResult.weights.map((w) => (
            <Button
              key={String(w.id)}
              size="sm"
              variant="ghost"
              title={`${w.label ?? `Mode ${w.id}`} — ${formatResonanceNumber(w.frequencyGHz, 2, "GHz")} (η = ${formatResonanceNumber(w.eta, 2)})`}
              onClick={() => {
                analysisContext.patchFocus({ frequencyHz: w.frequencyGHz * 1e9 });
                resonanceModuleStore.patchState({
                  cursorWindowGHz: [
                    Math.max(0.1, w.frequencyGHz - 3 * w.fwhmGHz),
                    w.frequencyGHz + 3 * w.fwhmGHz,
                  ],
                });
              }}
              style={{
                display: "flex",
                flexDirection: "column",
                alignItems: "stretch",
                gap: 2,
                height: "auto",
                paddingBlock: 4,
                fontSize: "var(--fm-font-size-xs)",
              }}
            >
              <span
                style={{
                  overflow: "hidden",
                  textOverflow: "ellipsis",
                  whiteSpace: "nowrap",
                  textAlign: "left",
                  fontWeight: 500,
                }}
              >
                {w.label ?? `Mode ${w.id}`}
              </span>
              <span
                style={{
                  display: "flex",
                  justifyContent: "space-between",
                  color: "var(--fm-text-muted)",
                  fontSize: "var(--fm-font-size-2xs)",
                }}
              >
                <span>{formatResonanceNumber(w.frequencyGHz, 2, "GHz")}</span>
                <span>η = {formatResonanceNumber(w.eta, 2)}</span>
              </span>
            </Button>
          ))}
        </div>
      </div>
    </div>
  );
}
