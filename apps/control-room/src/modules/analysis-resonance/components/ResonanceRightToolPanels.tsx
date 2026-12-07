"use client";

import { useCallback, useContext, useEffect, useState, useSyncExternalStore, type JSX } from "react";
import { Activity, Download, Layers, Radio } from "lucide-react";

import { KernelContext } from "@/kernel/KernelContext";
import {
  useAnalysisContextSelector,
  useAnalysisContextStore,
  useDerivedDatasetRegistry,
  type ActiveResultFieldPlane,
  type AnalyzeModulePanelProps,
  type AnalyzeRightToolPanelDescriptor,
  type AnalyzeSplitMode,
} from "@/kernel/analysis";
import type { ModeScalarRepresentation } from "@/shared/domain/analysis/modeDiagnostics";
import type {
  ResonanceFitModel,
  VirtualAntennaPreset,
} from "@/shared/domain/analysis/spectroscopyFitting";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";
import { NumericDraftInput } from "@/shared/ui/NumericDraftInput";
import { SegmentedControl } from "@/shared/ui/SegmentedControl";
import { Switch } from "@/shared/ui/Switch";
import {
  formatResonanceNumber,
  generateResonancePythonSnippet,
  resolveActiveEllipticity,
  resolveEffectiveMeffT,
  resolveResonanceBundle,
} from "../resonanceModel";
import { resonanceModuleStore, useResonanceSelector } from "../resonanceStore";

function FmrFitsToolPanel(_props: AnalyzeModulePanelProps): JSX.Element {
  const analysisContext = useAnalysisContextStore();
  const derivedRegistry = useDerivedDatasetRegistry();
  const activeSource = useAnalysisContextSelector((s) => s.activeSource);
  const activeDerivedDatasetId = useAnalysisContextSelector((s) => s.activeDerivedDatasetId);
  const material = useResonanceSelector((s) => s.material);
  const showChiImag = useResonanceSelector((s) => s.showChiImag);
  const showChiReal = useResonanceSelector((s) => s.showChiReal);
  const showPowerAbs = useResonanceSelector((s) => s.showPowerAbs);
  const showPhase = useResonanceSelector((s) => s.showPhase);
  const showFitOverlay = useResonanceSelector((s) => s.showFitOverlay);
  const showResiduals = useResonanceSelector((s) => s.showResiduals);
  const fitModel = useResonanceSelector((s) => s.fitModel);
  const analyticOverlayEnabled = useAnalysisContextSelector((s) => s.analyticOverlayEnabled);
  const [, setRegistryRev] = useState(0);
  useEffect(() => derivedRegistry.subscribe(() => setRegistryRev((n) => n + 1)), [derivedRegistry]);
  const activeDataset = activeDerivedDatasetId
    ? derivedRegistry.get(activeDerivedDatasetId)
    : null;
  const isSimulated =
    Boolean(activeDataset && activeDataset.isSynthetic !== true) ||
    Boolean(activeSource && (activeSource.kind === "saved-run" || activeSource.kind === "active-study"));

  return (
    <div style={{ display: "grid", gap: "var(--fm-space-3)", padding: "var(--fm-space-3)", minInlineSize: 0 }}>
      <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between" }}>
        <strong style={{ fontSize: "var(--fm-font-size-sm)" }}>FMR Channels &amp; Fits</strong>
        <Badge variant={isSimulated ? "accent" : "warning"}>
          {isSimulated ? "SIMULATED" : "ANALYTIC MODEL"}
        </Badge>
      </div>

      <div style={{ display: "grid", gap: "var(--fm-space-1)", fontSize: "var(--fm-font-size-xs)" }}>
        <label style={{ display: "flex", alignItems: "center", justifyContent: "space-between" }}>
          <span>χ″(f) Absorption</span>
          <Switch aria-label="Show imaginary susceptibility absorption" checked={showChiImag} onCheckedChange={(v) => resonanceModuleStore.patchState({ showChiImag: v })} />
        </label>
        <label style={{ display: "flex", alignItems: "center", justifyContent: "space-between" }}>
          <span>χ′(f) Dispersion</span>
          <Switch aria-label="Show real susceptibility dispersion" checked={showChiReal} onCheckedChange={(v) => resonanceModuleStore.patchState({ showChiReal: v })} />
        </label>
        <label style={{ display: "flex", alignItems: "center", justifyContent: "space-between" }}>
          <span>P_abs(f) Power</span>
          <Switch aria-label="Show absorbed power spectrum" checked={showPowerAbs} onCheckedChange={(v) => resonanceModuleStore.patchState({ showPowerAbs: v })} />
        </label>
        <label style={{ display: "flex", alignItems: "center", justifyContent: "space-between" }}>
          <span>arg χ(f) Phase</span>
          <Switch aria-label="Show susceptibility phase" checked={showPhase} onCheckedChange={(v) => resonanceModuleStore.patchState({ showPhase: v })} />
        </label>
        <label style={{ display: "flex", alignItems: "center", justifyContent: "space-between" }}>
          <span>Inline Peak Fit Overlay</span>
          <Switch aria-label="Show inline peak fit overlay" checked={showFitOverlay} onCheckedChange={(v) => resonanceModuleStore.patchState({ showFitOverlay: v })} />
        </label>
        <label style={{ display: "flex", alignItems: "center", justifyContent: "space-between" }}>
          <span>Fit Residuals</span>
          <Switch aria-label="Show fit residuals" checked={showResiduals} onCheckedChange={(v) => resonanceModuleStore.patchState({ showResiduals: v })} />
        </label>
      </div>

      <SegmentedControl<ResonanceFitModel>
        aria-label="Peak fit model"
        options={[
          { label: "Lorentzian", value: "lorentzian" },
          { label: "Dyson", value: "dyson" },
          { label: "Fano", value: "fano" },
        ]}
        value={fitModel}
        onValueChange={(next) => resonanceModuleStore.patchState({ fitModel: next })}
      />

      <label style={{ display: "flex", alignItems: "center", justifyContent: "space-between", fontSize: "var(--fm-font-size-xs)" }}>
        <span>ANALYTIC MODEL Kittel &amp; Gilbert</span>
        <Switch
          aria-label="Show analytic Kittel and Gilbert guides"
          checked={analyticOverlayEnabled}
          onCheckedChange={(v) => analysisContext.setAnalyticOverlayEnabled(v)}
        />
      </label>

      <SegmentedControl<"in_plane" | "oop">
        aria-label="FMR magnetic field geometry"
        options={[
          { label: "In-Plane (∥)", value: "in_plane" },
          { label: "OOP (⊥)", value: "oop" },
        ]}
        value={material.geometry}
        onValueChange={(next) => resonanceModuleStore.patchMaterial({ geometry: next })}
      />

      <div style={{ display: "grid", gridTemplateColumns: "repeat(auto-fit, minmax(min(100%, 116px), 1fr))", gap: "var(--fm-space-2)", fontSize: "var(--fm-font-size-xs)" }}>
        <label style={{ display: "grid", gap: 4, minWidth: 0 }}>
          <span>M<sub>s</sub> (kA/m)</span>
          <NumericDraftInput
            min={1}
            value={Math.round(material.Ms / 1e3)}
            onCommit={(v) => {
              if (v !== null && v > 0) resonanceModuleStore.patchMaterial({ Ms: v * 1e3 });
            }}
          />
        </label>
        <label style={{ display: "grid", gap: 4, minWidth: 0 }}>
          <span>μ₀H₀ (mT)</span>
          <NumericDraftInput
            min={0}
            formatValue={(v) => String(Number(v.toFixed(1)))}
            value={material.H0_mT}
            onCommit={(v) => {
              if (v !== null && v >= 0) resonanceModuleStore.patchMaterial({ H0_mT: v });
            }}
          />
        </label>
        <label style={{ display: "grid", gap: 4, minWidth: 0 }}>
          <span>μ₀H<sub>k</sub> (mT)</span>
          <NumericDraftInput
            formatValue={(v) => String(Number(v.toFixed(2)))}
            value={material.Hk_T * 1e3}
            onCommit={(v) => {
              if (v !== null) resonanceModuleStore.patchMaterial({ Hk_T: v * 1e-3 });
            }}
          />
        </label>
        <label style={{ display: "grid", gap: 4, minWidth: 0 }}>
          <span>K<sub>u⊥</sub> (kJ/m³)</span>
          <NumericDraftInput
            formatValue={(v) => String(Number(v.toFixed(1)))}
            value={material.Ku_perp_kJpm3 ?? 0}
            onCommit={(v) => {
              if (v !== null) resonanceModuleStore.patchMaterial({ Ku_perp_kJpm3: v });
            }}
          />
        </label>
        <label style={{ display: "grid", gap: 4, minWidth: 0 }}>
          <span>A<sub>ex</sub> (pJ/m)</span>
          <NumericDraftInput
            min={0}
            formatValue={(v) => String(Number(v.toFixed(2)))}
            value={material.Aex * 1e12}
            onCommit={(v) => {
              if (v !== null && v >= 0) resonanceModuleStore.patchMaterial({ Aex: v * 1e-12 });
            }}
          />
        </label>
        <label style={{ display: "grid", gap: 4, minWidth: 0 }}>
          <span>Thickness d (nm)</span>
          <NumericDraftInput
            min={0.5}
            value={material.d_nm}
            onCommit={(v) => {
              if (v !== null && v > 0) resonanceModuleStore.patchMaterial({ d_nm: v });
            }}
          />
        </label>
        <label style={{ display: "grid", gap: 4, minWidth: 0 }}>
          <span>Gilbert α</span>
          <NumericDraftInput
            min={0}
            value={material.alpha}
            onCommit={(v) => {
              if (v !== null && v >= 0) resonanceModuleStore.patchMaterial({ alpha: v });
            }}
          />
        </label>
        <label style={{ display: "grid", gap: 4, minWidth: 0 }}>
          <span>Δf₀ (GHz)</span>
          <NumericDraftInput
            min={0}
            value={material.df0GHz}
            onCommit={(v) => {
              if (v !== null && v >= 0) resonanceModuleStore.patchMaterial({ df0GHz: v });
            }}
          />
        </label>
        <label style={{ display: "grid", gap: 4, minWidth: 0 }}>
          <span>γ/2π (GHz/T)</span>
          <NumericDraftInput
            min={1}
            value={material.gamma}
            onCommit={(v) => {
              if (v !== null && v > 0) resonanceModuleStore.patchMaterial({ gamma: v });
            }}
          />
        </label>
        <label style={{ display: "grid", gap: 4, minWidth: 0 }}>
          <span>
            {material.useExactEllipticity !== false ? "Exact ε(H₀)" : "Manual ε"}
          </span>
          <NumericDraftInput
            min={1}
            disabled={material.useExactEllipticity !== false}
            formatValue={(v) => String(Number(v.toFixed(3)))}
            value={resolveActiveEllipticity(material)}
            onCommit={(v) => {
              if (v !== null && v >= 1) resonanceModuleStore.patchMaterial({ ellipticity: v });
            }}
          />
        </label>
      </div>

      <div
        style={{
          fontSize: "var(--fm-font-size-xs)",
          color: "var(--fm-text-muted)",
          fontVariantNumeric: "tabular-nums",
          display: "flex",
          justifyContent: "space-between",
          padding: "var(--fm-space-1) var(--fm-space-2)",
          borderRadius: "var(--fm-radius-sm)",
          background: "var(--fm-bg-surface)",
          border: "1px solid var(--fm-border-subtle)",
        }}
      >
        <span>μ₀M<sub>eff</sub></span>
        <strong>{formatResonanceNumber(resolveEffectiveMeffT(material) * 1e3, 1, "mT")}</strong>
      </div>

      <div style={{ display: "grid", gap: "var(--fm-space-1)", fontSize: "var(--fm-font-size-xs)" }}>
        <label style={{ display: "flex", alignItems: "center", justifyContent: "space-between" }}>
          <span>Exact Kittel ε(H₀)</span>
          <Switch
            aria-label="Use exact Kittel ellipticity factor"
            checked={material.useExactEllipticity !== false}
            onCheckedChange={(v) => resonanceModuleStore.patchMaterial({ useExactEllipticity: v })}
          />
        </label>
        <label style={{ display: "flex", alignItems: "center", justifyContent: "space-between" }}>
          <span>Show PSSW (n=1) branch</span>
          <Switch
            aria-label="Show PSSW n=1 standing wave branch"
            checked={material.showPssw}
            onCheckedChange={(v) => resonanceModuleStore.patchMaterial({ showPssw: v })}
          />
        </label>
        <label style={{ display: "flex", alignItems: "center", justifyContent: "space-between" }}>
          <span>Fit γ/2π (free g-factor)</span>
          <Switch
            aria-label="Fit gyromagnetic ratio as free parameter"
            checked={Boolean(material.fitGamma)}
            onCheckedChange={(v) => resonanceModuleStore.patchMaterial({ fitGamma: v })}
          />
        </label>
      </div>
    </div>
  );
}

function AntennaUblsToolPanel(_props: AnalyzeModulePanelProps): JSX.Element {
  const antennaPreset = useResonanceSelector((s) => s.antennaPreset);
  const antennaConfig = useResonanceSelector((s) => s.antennaConfig);
  const useAntennaReweighting = useResonanceSelector((s) => s.useAntennaReweighting);

  const usesSignalWidth = antennaPreset === "microstrip" || antennaPreset === "cpw";
  const usesCpwGap = antennaPreset === "cpw";
  const usesStandoff = antennaPreset === "microstrip" || antennaPreset === "cpw";
  const usesSpot = antennaPreset === "ubls";

  return (
    <div style={{ display: "grid", gap: "var(--fm-space-3)", padding: "var(--fm-space-3)", minInlineSize: 0 }}>
      <strong style={{ fontSize: "var(--fm-font-size-sm)" }}>Virtual Antenna / μ-BLS</strong>

      <label style={{ display: "flex", alignItems: "center", justifyContent: "space-between", fontSize: "var(--fm-font-size-xs)" }}>
        <span>Apply virtual antenna re-weighting</span>
        <Switch
          aria-label="Apply virtual antenna re-weighting"
          checked={useAntennaReweighting}
          onCheckedChange={(v) => resonanceModuleStore.patchState({ useAntennaReweighting: v })}
        />
      </label>

      <SegmentedControl<VirtualAntennaPreset>
        aria-label="Antenna emulator geometry"
        columns={2}
        options={[
          { label: "Uniform", value: "uniform" },
          { label: "Strip", value: "microstrip" },
          { label: "CPW", value: "cpw" },
          { label: "μ-BLS", value: "ubls" },
        ]}
        value={antennaPreset}
        onValueChange={(next) => resonanceModuleStore.setAntennaPreset(next)}
      />

      <div style={{ display: "grid", gridTemplateColumns: "repeat(auto-fit, minmax(min(100%, 116px), 1fr))", gap: "var(--fm-space-2)", fontSize: "var(--fm-font-size-xs)" }}>
        <label style={{ display: "grid", gap: 4, minWidth: 0, opacity: usesSignalWidth ? 1 : 0.55 }}>
          <span>Signal w_s (μm)</span>
          <NumericDraftInput
            disabled={!usesSignalWidth}
            min={0.01}
            value={antennaConfig.signalWidthUm ?? 2.0}
            onCommit={(v) => {
              if (v !== null && v > 0) resonanceModuleStore.patchAntennaConfig({ signalWidthUm: v });
            }}
          />
        </label>
        <label style={{ display: "grid", gap: 4, minWidth: 0, opacity: usesCpwGap ? 1 : 0.55 }}>
          <span>CPW Gap g (μm)</span>
          <NumericDraftInput
            disabled={!usesCpwGap}
            min={0.01}
            value={antennaConfig.gapUm ?? 1.0}
            onCommit={(v) => {
              if (v !== null && v > 0) resonanceModuleStore.patchAntennaConfig({ gapUm: v });
            }}
          />
        </label>
        <label style={{ display: "grid", gap: 4, minWidth: 0, opacity: usesStandoff ? 1 : 0.55 }}>
          <span>Standoff h (μm)</span>
          <NumericDraftInput
            disabled={!usesStandoff}
            min={0.001}
            value={antennaConfig.standoffUm ?? 0.25}
            onCommit={(v) => {
              if (v !== null && v > 0) resonanceModuleStore.patchAntennaConfig({ standoffUm: v });
            }}
          />
        </label>
        <label style={{ display: "grid", gap: 4, minWidth: 0, opacity: usesSpot ? 1 : 0.55 }}>
          <span>μ-BLS Spot (μm)</span>
          <NumericDraftInput
            disabled={!usesSpot}
            min={0.05}
            value={antennaConfig.spotDiameterUm ?? 0.3}
            onCommit={(v) => {
              if (v !== null && v > 0) resonanceModuleStore.patchAntennaConfig({ spotDiameterUm: v });
            }}
          />
        </label>
      </div>
    </div>
  );
}

function ResonanceModeToolPanel(_props: AnalyzeModulePanelProps): JSX.Element {
  const analysisContext = useAnalysisContextStore();
  const activeField = useAnalysisContextSelector((s) => s.activeResultFieldRef);
  const spatialPlane = useAnalysisContextSelector((s) => s.spatialVisualization.plane);
  const splitMode = useAnalysisContextSelector((s) => s.splitMode);

  return (
    <div style={{ display: "grid", gap: "var(--fm-space-3)", padding: "var(--fm-space-3)", minInlineSize: 0 }}>
      <strong style={{ fontSize: "var(--fm-font-size-sm)" }}>2D / 3D Harmonic Mode</strong>

      <SegmentedControl<AnalyzeSplitMode>
        aria-label="Master detail split mode"
        options={[
          { label: "Solo", value: "solo" },
          { label: "+ 2D", value: "split-2d" },
          { label: "+ 3D", value: "split-3d" },
          { label: "A vs B", value: "compare-ab" },
        ]}
        value={splitMode}
        onValueChange={(next) => analysisContext.setSplitMode(next)}
      />

      {activeField ? (
        <div style={{ display: "grid", gap: "var(--fm-space-2)", fontSize: "var(--fm-font-size-xs)" }}>
          <div>Active Field: {activeField.label}</div>
          <SegmentedControl<ModeScalarRepresentation>
            aria-label="Mode representation"
            options={[
              { label: "|m̃|", value: "amplitude" },
              { label: "φ", value: "phase" },
              { label: "Re", value: "phasor" },
              { label: "s₃", value: "chirality" },
            ]}
            value={activeField.representation}
            onValueChange={(representation) =>
              analysisContext.setActiveResultFieldRef({ ...activeField, representation })
            }
          />
          <SegmentedControl<ActiveResultFieldPlane>
            aria-label="Slice plane"
            options={[
              { label: "XY", value: "xy" },
              { label: "XZ", value: "xz" },
              { label: "YZ", value: "yz" },
            ]}
            value={spatialPlane}
            onValueChange={(plane) => {
              analysisContext.patchSpatialVisualization({ plane });
              analysisContext.setActiveResultFieldRef({ ...activeField, plane });
            }}
          />
        </div>
      ) : (
        <p style={{ margin: 0, fontSize: "var(--fm-font-size-xs)", color: "var(--fm-text-muted)" }}>
          Select a driven resonance frequency with a saved spatial harmonic field to inspect it in Analyze 2D / 3D.
        </p>
      )}
    </div>
  );
}

function ResonanceExportToolPanel(_props: AnalyzeModulePanelProps): JSX.Element {
  const kernel = useContext(KernelContext);
  const kernelApi = kernel?.api;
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
  const material = useResonanceSelector((s) => s.material);
  const antennaPreset = useResonanceSelector((s) => s.antennaPreset);
  const antennaConfig = useResonanceSelector((s) => s.antennaConfig);
  const useAntennaReweighting = useResonanceSelector((s) => s.useAntennaReweighting);
  const fitModel = useResonanceSelector((s) => s.fitModel);
  const fitChannel = useResonanceSelector((s) => s.fitChannel);
  const cursorWindowGHz = useResonanceSelector((s) => s.cursorWindowGHz);
  const nativeEigenModes = useResonanceSelector((s) => s.nativeEigenModes);
  const [, setRegistryRev] = useState(0);
  const [copyMessage, setCopyMessage] = useState<string | null>(null);

  useEffect(() => derivedRegistry.subscribe(() => setRegistryRev((n) => n + 1)), [derivedRegistry]);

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

  const snippet = generateResonancePythonSnippet(
    material,
    antennaPreset,
    fitModel,
    bundle.peakFit,
  );

  const handleCopy = async () => {
    try {
      if (typeof navigator !== "undefined" && navigator.clipboard?.writeText) {
        await navigator.clipboard.writeText(snippet);
        setCopyMessage("Copied Python resonance script to clipboard.");
        setTimeout(() => setCopyMessage(null), 1800);
        return;
      }
    } catch {
      // Clipboard unavailable
    }
    setCopyMessage("Clipboard unavailable in this browser context.");
    setTimeout(() => setCopyMessage(null), 2200);
  };

  return (
    <div style={{ display: "grid", gap: "var(--fm-space-3)", padding: "var(--fm-space-3)", minInlineSize: 0 }}>
      <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between" }}>
        <strong style={{ fontSize: "var(--fm-font-size-sm)" }}>Export &amp; Python</strong>
        <Button size="sm" variant="secondary" onClick={() => void handleCopy()}>
          {copyMessage ? "Copied" : "Copy Python"}
        </Button>
      </div>
      {copyMessage ? (
        <div role="status" aria-live="polite" style={{ fontSize: "var(--fm-font-size-2xs)", color: "var(--fm-text-secondary)" }}>
          {copyMessage}
        </div>
      ) : null}
      <div style={{ fontSize: "var(--fm-font-size-xs)", color: "var(--fm-text-muted)", fontVariantNumeric: "tabular-nums" }}>
        Fit summary: f_r = {formatResonanceNumber(bundle.peakFit.fResHz * 1e-9, 3, "GHz")} · Q ={" "}
        {formatResonanceNumber(bundle.peakFit.qFactor, 1)}
      </div>
      <pre
        style={{
          margin: 0,
          padding: "var(--fm-space-2)",
          border: "1px solid var(--fm-border-default)",
          borderRadius: "var(--fm-radius-md)",
          background: "var(--fm-bg-canvas)",
          color: "var(--fm-text-secondary)",
          fontFamily: "var(--fm-font-mono)",
          fontSize: 11,
          overflowX: "auto",
          maxHeight: 320,
        }}
      >
        {snippet}
      </pre>
    </div>
  );
}

export const RESONANCE_RIGHT_TOOL_PANELS: readonly AnalyzeRightToolPanelDescriptor[] = [
  {
    id: "fmr-fits",
    label: "FMR & Fits",
    icon: Activity,
    Component: FmrFitsToolPanel,
  },
  {
    id: "antenna-ubls",
    label: "Antenna / μ-BLS",
    icon: Radio,
    Component: AntennaUblsToolPanel,
  },
  {
    id: "mode-2d-3d",
    label: "2D/3D Mode",
    icon: Layers,
    Component: ResonanceModeToolPanel,
  },
  {
    id: "export-python",
    label: "Export & Python",
    icon: Download,
    Component: ResonanceExportToolPanel,
  },
];
