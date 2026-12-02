"use client";

import { useState, type JSX } from "react";
import { Compass, Download, Layers, Sliders } from "lucide-react";

import {
  analysisContextStore,
  useAnalysisContextSelector,
  type ActiveResultFieldPlane,
  type AnalyzeModulePanelProps,
  type AnalyzeRightToolPanelDescriptor,
  type AnalyzeSplitMode,
} from "@/kernel/analysis";
import type { DispersionPathKind } from "@/shared/domain/analysis/magnonicsPhysics";
import type { ModeScalarRepresentation } from "@/shared/domain/analysis/modeDiagnostics";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";
import { Input } from "@/shared/ui/Input";
import { SegmentedControl } from "@/shared/ui/SegmentedControl";
import { Slider } from "@/shared/ui/Slider";
import { Switch } from "@/shared/ui/Switch";
import {
  formatScientificNumber,
  generateDispersionPythonSnippet,
  type DispersionUiRegime,
} from "../dispersionModel";
import { dispersionModuleStore, useDispersionSelector } from "../dispersionStore";

function DispersionKsToolPanel(_props: AnalyzeModulePanelProps): JSX.Element {
  const uiRegime = useDispersionSelector((s) => s.uiRegime);
  const material = useDispersionSelector((s) => s.material);
  const showPssw = useDispersionSelector((s) => s.showPssw);
  const showBaseIfcs = useDispersionSelector((s) => s.showBaseIfcs);
  const analyticOverlayEnabled = useAnalysisContextSelector((s) => s.analyticOverlayEnabled);

  const updateNum = (field: keyof typeof material, raw: string) => {
    const val = Number(raw);
    if (Number.isFinite(val)) {
      dispersionModuleStore.patchMaterial({ [field]: val });
    }
  };

  return (
    <div style={{ display: "grid", gap: "var(--fm-space-3)", padding: "var(--fm-space-3)", minInlineSize: 0 }}>
      <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between" }}>
        <strong style={{ fontSize: "var(--fm-font-size-sm)" }}>Kalinikos–Slavin &amp; DMI</strong>
        <Badge variant="warning">ANALYTIC MODEL</Badge>
      </div>

      <label style={{ display: "flex", alignItems: "center", justifyContent: "space-between", fontSize: "var(--fm-font-size-xs)" }}>
        <span>Show ANALYTIC MODEL surface</span>
        <Switch
          checked={analyticOverlayEnabled}
          onCheckedChange={(checked) => analysisContextStore.setAnalyticOverlayEnabled(checked)}
          aria-label="Toggle ANALYTIC MODEL overlay"
        />
      </label>

      <SegmentedControl<DispersionUiRegime>
        aria-label="Dispersion regime"
        options={[
          { label: "DE/BV", value: "dipolar_de_bv" },
          { label: "Exchange", value: "exchange_wide" },
          { label: "OOP", value: "oop_fvmsw" },
        ]}
        value={uiRegime}
        onValueChange={(next) => dispersionModuleStore.setUiRegime(next)}
      />

      <div style={{ display: "grid", gridTemplateColumns: "1fr 1fr", gap: "var(--fm-space-2)", fontSize: "var(--fm-font-size-xs)" }}>
        <label style={{ display: "grid", gap: 4 }}>
          <span>M_s (kA/m)</span>
          <Input
            type="number"
            value={Math.round(material.Ms / 1e3)}
            onChange={(e) => {
              const v = Number(e.target.value);
              if (Number.isFinite(v) && v > 0) dispersionModuleStore.patchMaterial({ Ms: v * 1e3 });
            }}
          />
        </label>
        <label style={{ display: "grid", gap: 4 }}>
          <span>A_ex (pJ/m)</span>
          <Input
            type="number"
            step="0.5"
            value={Number((material.Aex * 1e12).toFixed(2))}
            onChange={(e) => {
              const v = Number(e.target.value);
              if (Number.isFinite(v) && v >= 0) dispersionModuleStore.patchMaterial({ Aex: v * 1e-12 });
            }}
          />
        </label>
        <label style={{ display: "grid", gap: 4 }}>
          <span>μ₀H₀ (mT)</span>
          <Input
            type="number"
            step="5"
            value={material.H0_mT}
            onChange={(e) => updateNum("H0_mT", e.target.value)}
          />
        </label>
        <label style={{ display: "grid", gap: 4 }}>
          <span>Thickness d (nm)</span>
          <Input
            type="number"
            step="2"
            value={material.d_nm}
            onChange={(e) => updateNum("d_nm", e.target.value)}
          />
        </label>
        <label style={{ display: "grid", gap: 4 }}>
          <span>D_int (mJ/m²)</span>
          <Input
            type="number"
            step="0.1"
            value={material.D_int_mJpm2}
            onChange={(e) => updateNum("D_int_mJpm2", e.target.value)}
          />
        </label>
        <label style={{ display: "grid", gap: 4 }}>
          <span>θ_H (deg)</span>
          <Input
            type="number"
            min={0}
            max={90}
            step={5}
            value={material.theta_H_deg}
            onChange={(e) => updateNum("theta_H_deg", e.target.value)}
          />
        </label>
        <label style={{ display: "grid", gap: 4 }}>
          <span>γ/2π (GHz/T)</span>
          <Input
            type="number"
            step="0.05"
            value={material.gamma ?? 28.02495}
            onChange={(e) => updateNum("gamma", e.target.value)}
          />
        </label>
        <label style={{ display: "grid", gap: 4 }}>
          <span>Gilbert α</span>
          <Input
            type="number"
            step="0.001"
            value={material.alpha}
            onChange={(e) => updateNum("alpha", e.target.value)}
          />
        </label>
      </div>

      <label style={{ display: "flex", alignItems: "center", justifyContent: "space-between", fontSize: "var(--fm-font-size-xs)" }}>
        <span>PSSW n = 1 subband</span>
        <Switch
          checked={showPssw}
          onCheckedChange={(checked) => dispersionModuleStore.patchState({ showPssw: checked })}
        />
      </label>

      <label style={{ display: "flex", alignItems: "center", justifyContent: "space-between", fontSize: "var(--fm-font-size-xs)" }}>
        <span>Project base-plane IFCs</span>
        <Switch
          checked={showBaseIfcs}
          onCheckedChange={(checked) => dispersionModuleStore.patchState({ showBaseIfcs: checked })}
        />
      </label>
    </div>
  );
}

function IfcCausticsToolPanel(_props: AnalyzeModulePanelProps): JSX.Element {
  const showVgArrows = useDispersionSelector((s) => s.showVgArrows);
  const showCaustics = useDispersionSelector((s) => s.showCaustics);
  const showDmiGhost = useDispersionSelector((s) => s.showDmiGhost);
  const pathKind = useDispersionSelector((s) => s.pathKind);
  const angleDeg = useDispersionSelector((s) => s.angleDeg);
  const selectedPoint = useDispersionSelector((s) => s.selectedPoint);

  return (
    <div style={{ display: "grid", gap: "var(--fm-space-3)", padding: "var(--fm-space-3)", minInlineSize: 0 }}>
      <strong style={{ fontSize: "var(--fm-font-size-sm)" }}>IFC, Caustics &amp; 1D Cut</strong>

      <label style={{ display: "flex", alignItems: "center", justifyContent: "space-between", fontSize: "var(--fm-font-size-xs)" }}>
        <span>Group velocity arrows (v_g)</span>
        <Switch
          checked={showVgArrows}
          onCheckedChange={(v) => dispersionModuleStore.patchState({ showVgArrows: v })}
        />
      </label>

      <label style={{ display: "flex", alignItems: "center", justifyContent: "space-between", fontSize: "var(--fm-font-size-xs)" }}>
        <span>Caustic inflection detector (κ_IFC = 0)</span>
        <Switch
          checked={showCaustics}
          onCheckedChange={(v) => dispersionModuleStore.patchState({ showCaustics: v })}
        />
      </label>

      <label style={{ display: "flex", alignItems: "center", justifyContent: "space-between", fontSize: "var(--fm-font-size-xs)" }}>
        <span>DMI non-reciprocity f(−k) ghost</span>
        <Switch
          checked={showDmiGhost}
          onCheckedChange={(v) => dispersionModuleStore.patchState({ showDmiGhost: v })}
        />
      </label>

      <div style={{ display: "grid", gap: "var(--fm-space-1)" }}>
        <span style={{ fontSize: "var(--fm-font-size-xs)", color: "var(--fm-text-muted)" }}>1D Cut Direction</span>
        <SegmentedControl<DispersionPathKind>
          aria-label="1D dispersion path"
          options={[
            { label: "DE", value: "de" },
            { label: "BV", value: "bv" },
            { label: "θ_k", value: "angle" },
            { label: "BZ", value: "bz" },
          ]}
          value={pathKind}
          onValueChange={(next) => dispersionModuleStore.patchState({ pathKind: next })}
        />
      </div>

      {pathKind === "angle" && (
        <div style={{ display: "grid", gap: 4, fontSize: "var(--fm-font-size-xs)" }}>
          <span>Cut Angle θ_k = {formatScientificNumber(angleDeg, 0, "°")}</span>
          <Slider
            aria-label="Cut angle theta_k"
            min={0}
            max={90}
            step={1}
            value={[angleDeg]}
            onValueChange={(vals) => {
              const v = vals[0];
              if (v !== undefined) dispersionModuleStore.patchState({ angleDeg: v });
            }}
          />
        </div>
      )}

      {selectedPoint && (
        <div
          style={{
            display: "grid",
            gap: 4,
            padding: "var(--fm-space-2)",
            border: "1px solid var(--fm-border-default)",
            borderRadius: "var(--fm-radius-md)",
            fontSize: "var(--fm-font-size-xs)",
            fontVariantNumeric: "tabular-nums",
          }}
        >
          <strong>Selected k* Diagnostics</strong>
          <span>
            k = ({formatScientificNumber(selectedPoint.kzRadPerUm, 2)},{" "}
            {formatScientificNumber(selectedPoint.kyRadPerUm, 2)}) rad/μm
          </span>
          <span>f = {formatScientificNumber(selectedPoint.freqGHz, 3, "GHz")}</span>
          <span>|v_g| = {formatScientificNumber(selectedPoint.grad.vgMagKmPerS, 2, "km/s")}</span>
          <span>Walk-off ψ = {formatScientificNumber(selectedPoint.grad.walkoffDeg, 1, "°")}</span>
          <span>κ_IFC = {formatScientificNumber(selectedPoint.grad.kappaIfc, 3, "μm/rad")}</span>
        </div>
      )}
    </div>
  );
}

function DispersionModeToolPanel(_props: AnalyzeModulePanelProps): JSX.Element {
  const activeField = useAnalysisContextSelector((s) => s.activeResultFieldRef);
  const splitMode = useAnalysisContextSelector((s) => s.splitMode);
  const analyticOnlyNotice = useAnalysisContextSelector((s) => s.analyticOnlyNotice);
  const analyticOnlyNoticeMessage = useAnalysisContextSelector((s) => s.analyticOnlyNoticeMessage);

  return (
    <div style={{ display: "grid", gap: "var(--fm-space-3)", padding: "var(--fm-space-3)", minInlineSize: 0 }}>
      <strong style={{ fontSize: "var(--fm-font-size-sm)" }}>2D / 3D Spatial Mode</strong>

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

      {analyticOnlyNotice && (
        <div
          role="status"
          style={{
            padding: "var(--fm-space-2)",
            border: "1px solid var(--fm-warning)",
            borderRadius: "var(--fm-radius-md)",
            fontSize: "var(--fm-font-size-xs)",
            color: "var(--fm-warning-text)",
          }}
        >
          {analyticOnlyNoticeMessage}
        </div>
      )}

      {activeField ? (
        <div style={{ display: "grid", gap: "var(--fm-space-2)", fontSize: "var(--fm-font-size-xs)" }}>
          <div>Active Field: {activeField.label}</div>
          <SegmentedControl<ModeScalarRepresentation>
            aria-label="Spatial field representation"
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
          Click a simulated dispersion point with a spatial mode slice to inspect it in Analyze 2D / 3D.
        </p>
      )}
    </div>
  );
}

function DispersionExportToolPanel(_props: AnalyzeModulePanelProps): JSX.Element {
  const material = useDispersionSelector((s) => s.material);
  const uiRegime = useDispersionSelector((s) => s.uiRegime);
  const f0GHz = useDispersionSelector((s) => s.f0GHz) ?? 14.5;
  const pathKind = useDispersionSelector((s) => s.pathKind);
  const [copied, setCopied] = useState(false);

  const snippet = generateDispersionPythonSnippet(material, uiRegime, f0GHz, pathKind);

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

export const DISPERSION_RIGHT_TOOL_PANELS: readonly AnalyzeRightToolPanelDescriptor[] = [
  {
    id: "dispersion-ks",
    label: "Dispersion & KS",
    icon: Sliders,
    Component: DispersionKsToolPanel,
  },
  {
    id: "ifc-caustics",
    label: "IFC & Caustics",
    icon: Compass,
    Component: IfcCausticsToolPanel,
  },
  {
    id: "mode-2d-3d",
    label: "2D/3D Mode",
    icon: Layers,
    Component: DispersionModeToolPanel,
  },
  {
    id: "export-python",
    label: "Export & Python",
    icon: Download,
    Component: DispersionExportToolPanel,
  },
];
