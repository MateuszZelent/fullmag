"use client";

import { useState, type JSX } from "react";
import { Activity, Download, Layers, Radio } from "lucide-react";

import {
  analysisContextStore,
  derivedDatasetRegistry,
  useAnalysisContextSelector,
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
import { Input } from "@/shared/ui/Input";
import { SegmentedControl } from "@/shared/ui/SegmentedControl";
import { Switch } from "@/shared/ui/Switch";
import {
  formatResonanceNumber,
  generateResonancePythonSnippet,
  resolveResonanceBundle,
} from "../resonanceModel";
import { resonanceModuleStore, useResonanceSelector } from "../resonanceStore";

function FmrFitsToolPanel(_props: AnalyzeModulePanelProps): JSX.Element {
  const material = useResonanceSelector((s) => s.material);
  const showChiImag = useResonanceSelector((s) => s.showChiImag);
  const showChiReal = useResonanceSelector((s) => s.showChiReal);
  const showPowerAbs = useResonanceSelector((s) => s.showPowerAbs);
  const showPhase = useResonanceSelector((s) => s.showPhase);
  const showFitOverlay = useResonanceSelector((s) => s.showFitOverlay);
  const showResiduals = useResonanceSelector((s) => s.showResiduals);
  const fitModel = useResonanceSelector((s) => s.fitModel);
  const analyticOverlayEnabled = useAnalysisContextSelector((s) => s.analyticOverlayEnabled);

  return (
    <div style={{ display: "grid", gap: "var(--fm-space-3)", padding: "var(--fm-space-3)", minInlineSize: 0 }}>
      <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between" }}>
        <strong style={{ fontSize: "var(--fm-font-size-sm)" }}>FMR Channels &amp; Fits</strong>
        <Badge variant="warning">ANALYTIC MODEL</Badge>
      </div>

      <div style={{ display: "grid", gap: "var(--fm-space-1)", fontSize: "var(--fm-font-size-xs)" }}>
        <label style={{ display: "flex", alignItems: "center", justifyContent: "space-between" }}>
          <span>χ″(f) Absorption</span>
          <Switch checked={showChiImag} onCheckedChange={(v) => resonanceModuleStore.patchState({ showChiImag: v })} />
        </label>
        <label style={{ display: "flex", alignItems: "center", justifyContent: "space-between" }}>
          <span>χ′(f) Dispersion</span>
          <Switch checked={showChiReal} onCheckedChange={(v) => resonanceModuleStore.patchState({ showChiReal: v })} />
        </label>
        <label style={{ display: "flex", alignItems: "center", justifyContent: "space-between" }}>
          <span>P_abs(f) Power</span>
          <Switch checked={showPowerAbs} onCheckedChange={(v) => resonanceModuleStore.patchState({ showPowerAbs: v })} />
        </label>
        <label style={{ display: "flex", alignItems: "center", justifyContent: "space-between" }}>
          <span>arg χ(f) Phase</span>
          <Switch checked={showPhase} onCheckedChange={(v) => resonanceModuleStore.patchState({ showPhase: v })} />
        </label>
        <label style={{ display: "flex", alignItems: "center", justifyContent: "space-between" }}>
          <span>Inline Peak Fit Overlay</span>
          <Switch checked={showFitOverlay} onCheckedChange={(v) => resonanceModuleStore.patchState({ showFitOverlay: v })} />
        </label>
        <label style={{ display: "flex", alignItems: "center", justifyContent: "space-between" }}>
          <span>Fit Residuals</span>
          <Switch checked={showResiduals} onCheckedChange={(v) => resonanceModuleStore.patchState({ showResiduals: v })} />
        </label>
      </div>

      <SegmentedControl<ResonanceFitModel>
        aria-label="Peak fit model"
        options={[
          { label: "Lorentzian", value: "lorentzian" },
          { label: "Dyson", value: "dyson" },
        ]}
        value={fitModel}
        onValueChange={(next) => resonanceModuleStore.patchState({ fitModel: next })}
      />

      <label style={{ display: "flex", alignItems: "center", justifyContent: "space-between", fontSize: "var(--fm-font-size-xs)" }}>
        <span>ANALYTIC MODEL Kittel &amp; Gilbert</span>
        <Switch
          checked={analyticOverlayEnabled}
          onCheckedChange={(v) => analysisContextStore.setAnalyticOverlayEnabled(v)}
        />
      </label>

      <div style={{ display: "grid", gridTemplateColumns: "1fr 1fr", gap: "var(--fm-space-2)", fontSize: "var(--fm-font-size-xs)" }}>
        <label style={{ display: "grid", gap: 4 }}>
          <span>M_s (kA/m)</span>
          <Input
            type="number"
            value={Math.round(material.Ms / 1e3)}
            onChange={(e) => {
              const v = Number(e.target.value);
              if (Number.isFinite(v) && v > 0) resonanceModuleStore.patchMaterial({ Ms: v * 1e3 });
            }}
          />
        </label>
        <label style={{ display: "grid", gap: 4 }}>
          <span>μ₀H_k (mT)</span>
          <Input
            type="number"
            step="1"
            value={Number((material.Hk_T * 1e3).toFixed(2))}
            onChange={(e) => {
              const v = Number(e.target.value);
              if (Number.isFinite(v)) resonanceModuleStore.patchMaterial({ Hk_T: v * 1e-3 });
            }}
          />
        </label>
        <label style={{ display: "grid", gap: 4 }}>
          <span>Gilbert α</span>
          <Input
            type="number"
            step="0.001"
            value={material.alpha}
            onChange={(e) => {
              const v = Number(e.target.value);
              if (Number.isFinite(v) && v >= 0) resonanceModuleStore.patchMaterial({ alpha: v });
            }}
          />
        </label>
        <label style={{ display: "grid", gap: 4 }}>
          <span>Δf₀ (GHz)</span>
          <Input
            type="number"
            step="0.01"
            value={material.df0GHz}
            onChange={(e) => {
              const v = Number(e.target.value);
              if (Number.isFinite(v) && v >= 0) resonanceModuleStore.patchMaterial({ df0GHz: v });
            }}
          />
        </label>
        <label style={{ display: "grid", gap: 4 }}>
          <span>γ/2π (GHz/T)</span>
          <Input
            type="number"
            step="0.05"
            value={material.gamma}
            onChange={(e) => {
              const v = Number(e.target.value);
              if (Number.isFinite(v) && v > 0) resonanceModuleStore.patchMaterial({ gamma: v });
            }}
          />
        </label>
        <label style={{ display: "grid", gap: 4 }}>
          <span>Ellipticity ℰ</span>
          <Input
            type="number"
            step="0.05"
            min={1}
            value={material.ellipticity}
            onChange={(e) => {
              const v = Number(e.target.value);
              if (Number.isFinite(v) && v >= 1) resonanceModuleStore.patchMaterial({ ellipticity: v });
            }}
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

  return (
    <div style={{ display: "grid", gap: "var(--fm-space-3)", padding: "var(--fm-space-3)", minInlineSize: 0 }}>
      <strong style={{ fontSize: "var(--fm-font-size-sm)" }}>Virtual Antenna / μ-BLS</strong>

      <label style={{ display: "flex", alignItems: "center", justifyContent: "space-between", fontSize: "var(--fm-font-size-xs)" }}>
        <span>Apply virtual antenna re-weighting</span>
        <Switch
          checked={useAntennaReweighting}
          onCheckedChange={(v) => resonanceModuleStore.patchState({ useAntennaReweighting: v })}
        />
      </label>

      <SegmentedControl<VirtualAntennaPreset>
        aria-label="Antenna emulator geometry"
        options={[
          { label: "Uniform", value: "uniform" },
          { label: "Strip", value: "microstrip" },
          { label: "CPW", value: "cpw" },
          { label: "μ-BLS", value: "ubls" },
        ]}
        value={antennaPreset}
        onValueChange={(next) => resonanceModuleStore.setAntennaPreset(next)}
      />

      <div style={{ display: "grid", gridTemplateColumns: "1fr 1fr", gap: "var(--fm-space-2)", fontSize: "var(--fm-font-size-xs)" }}>
        <label style={{ display: "grid", gap: 4 }}>
          <span>Signal w_s (μm)</span>
          <Input
            type="number"
            step="0.2"
            value={antennaConfig.signalWidthUm ?? 2.0}
            onChange={(e) => {
              const v = Number(e.target.value);
              if (Number.isFinite(v) && v > 0) resonanceModuleStore.patchAntennaConfig({ signalWidthUm: v });
            }}
          />
        </label>
        <label style={{ display: "grid", gap: 4 }}>
          <span>CPW Gap g (μm)</span>
          <Input
            type="number"
            step="0.2"
            value={antennaConfig.gapUm ?? 1.0}
            onChange={(e) => {
              const v = Number(e.target.value);
              if (Number.isFinite(v) && v > 0) resonanceModuleStore.patchAntennaConfig({ gapUm: v });
            }}
          />
        </label>
        <label style={{ display: "grid", gap: 4 }}>
          <span>Standoff h (μm)</span>
          <Input
            type="number"
            step="0.05"
            value={antennaConfig.standoffUm ?? 0.25}
            onChange={(e) => {
              const v = Number(e.target.value);
              if (Number.isFinite(v) && v > 0) resonanceModuleStore.patchAntennaConfig({ standoffUm: v });
            }}
          />
        </label>
        <label style={{ display: "grid", gap: 4 }}>
          <span>μ-BLS Spot (μm)</span>
          <Input
            type="number"
            step="0.05"
            value={antennaConfig.spotDiameterUm ?? 0.3}
            onChange={(e) => {
              const v = Number(e.target.value);
              if (Number.isFinite(v) && v > 0) resonanceModuleStore.patchAntennaConfig({ spotDiameterUm: v });
            }}
          />
        </label>
      </div>
    </div>
  );
}

function ResonanceModeToolPanel(_props: AnalyzeModulePanelProps): JSX.Element {
  const activeField = useAnalysisContextSelector((s) => s.activeResultFieldRef);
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
        onValueChange={(next) => analysisContextStore.setSplitMode(next)}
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
              analysisContextStore.setActiveResultFieldRef({ ...activeField, representation })
            }
          />
          <SegmentedControl<ActiveResultFieldPlane>
            aria-label="Slice plane"
            options={[
              { label: "XY", value: "xy" },
              { label: "XZ", value: "xz" },
              { label: "YZ", value: "yz" },
            ]}
            value={activeField.plane}
            onValueChange={(plane) =>
              analysisContextStore.setActiveResultFieldRef({ ...activeField, plane })
            }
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
  const activeSource = useAnalysisContextSelector((s) => s.activeSource);
  const activeDerivedDatasetId = useAnalysisContextSelector((s) => s.activeDerivedDatasetId);
  const analyticOverlayEnabled = useAnalysisContextSelector((s) => s.analyticOverlayEnabled);
  const material = useResonanceSelector((s) => s.material);
  const antennaPreset = useResonanceSelector((s) => s.antennaPreset);
  const antennaConfig = useResonanceSelector((s) => s.antennaConfig);
  const useAntennaReweighting = useResonanceSelector((s) => s.useAntennaReweighting);
  const fitModel = useResonanceSelector((s) => s.fitModel);
  const fitChannel = useResonanceSelector((s) => s.fitChannel);
  const cursorWindowGHz = useResonanceSelector((s) => s.cursorWindowGHz);
  const [copied, setCopied] = useState(false);

  const bundle = resolveResonanceBundle({
    activeSource,
    activeDerivedDatasetId,
    registry: derivedDatasetRegistry,
    material,
    analyticOverlayEnabled,
    antennaPreset,
    antennaConfig,
    useAntennaReweighting,
    fitModel,
    fitChannel,
    cursorWindowGHz,
  });

  const snippet = generateResonancePythonSnippet(
    material,
    antennaPreset,
    fitModel,
    bundle.peakFit,
  );

  const handleCopy = () => {
    if (typeof navigator !== "undefined" && navigator.clipboard) {
      void navigator.clipboard.writeText(snippet);
    }
    setCopied(true);
    setTimeout(() => setCopied(false), 1800);
  };

  return (
    <div style={{ display: "grid", gap: "var(--fm-space-3)", padding: "var(--fm-space-3)", minInlineSize: 0 }}>
      <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between" }}>
        <strong style={{ fontSize: "var(--fm-font-size-sm)" }}>Export &amp; Python</strong>
        <Button size="sm" variant="secondary" onClick={handleCopy}>
          {copied ? "Copied" : "Copy Python"}
        </Button>
      </div>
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
