"use client";

import { useState, type JSX } from "react";
import { Box, Camera, Compass, Download, Layers, Sliders } from "lucide-react";

import {
  useAnalysisContextSelector,
  useAnalysisContextStore,
  type ActiveResultFieldPlane,
  type AnalyzeModulePanelProps,
  type AnalyzeRightToolPanelDescriptor,
  type AnalyzeSplitMode,
} from "@/kernel/analysis";
import {
  DISPERSION_MODEL_CATALOG,
  getDispersionModelMetadata,
  solveSafEquilibriumAngles,
  solveSmitBeljersEquilibrium,
  type DispersionModelId,
  type DispersionPathKind,
  type SafBranchSelection,
  type SurfacePinningMode,
} from "@/shared/domain/analysis/magnonicsPhysics";
import type { ModeScalarRepresentation } from "@/shared/domain/analysis/modeDiagnostics";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";
import { Input } from "@/shared/ui/Input";
import { SegmentedControl } from "@/shared/ui/SegmentedControl";
import { Slider } from "@/shared/ui/Slider";
import { Switch } from "@/shared/ui/Switch";
import {
  DISPERSION_MATERIAL_PRESETS,
  formatScientificNumber,
  generateDispersionPythonSnippet,
  type DispersionMaterialPresetId,
  type DispersionUiRegime,
} from "../dispersionModel";
import { dispersionModuleStore, useDispersionSelector } from "../dispersionStore";

function DispersionKsToolPanel(_props: AnalyzeModulePanelProps): JSX.Element {
  const analysisContext = useAnalysisContextStore();
  const uiRegime = useDispersionSelector((s) => s.uiRegime);
  const material = useDispersionSelector((s) => s.material);
  const showPssw = useDispersionSelector((s) => s.showPssw);
  const showBaseIfcs = useDispersionSelector((s) => s.showBaseIfcs);
  const analyticOverlayEnabled = useAnalysisContextSelector((s) => s.analyticOverlayEnabled);
  const [presetSelection, setPresetSelection] = useState<string>("");

  const modelMeta = getDispersionModelMetadata(material.model);
  const isOop = uiRegime === "oop_fvmsw" || material.theta_H_deg >= 89.5;
  const eq = solveSmitBeljersEquilibrium(
    material.H0_mT,
    isOop ? 90 : material.theta_H_deg,
    material.Ms,
    material.Ku_perp_kJpm3,
    material.Hk_inplane_mT,
  );
  const safEq =
    material.model === "saf_bilayer"
      ? solveSafEquilibriumAngles(
          material.H0_mT,
          material.Ms,
          material.d_nm,
          material.saf.Ms2,
          material.saf.d2_nm,
          material.saf.J1_mJpm2,
          material.saf.J2_mJpm2,
          material.Hk_inplane_mT,
          material.saf.Hk2_mT,
        )
      : null;

  const updateNum = (field: keyof typeof material, raw: string, minVal?: number) => {
    const val = Number(raw);
    if (Number.isFinite(val) && (minVal == null || val >= minVal)) {
      dispersionModuleStore.patchMaterial({ [field]: val });
    }
  };

  const updateSafNum = (field: keyof typeof material.saf, raw: string, minVal?: number) => {
    const val = Number(raw);
    if (Number.isFinite(val) && (minVal == null || val >= minVal)) {
      dispersionModuleStore.patchSaf({ [field]: val });
    }
  };

  const secondaryToggleLabel =
    material.model === "saf_bilayer"
      ? material.saf.branch === "optical"
        ? "Show Acoustic branch"
        : "Show Optical branch"
      : material.model === "ks_matrix"
        ? `Show hybridized n = ${material.subbandIndex + 1}`
        : `Show PSSW n = ${material.subbandIndex + 1}`;

  return (
    <div style={{ display: "grid", gap: "var(--fm-space-3)", padding: "var(--fm-space-3)", minInlineSize: 0 }}>
      <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: "var(--fm-space-2)" }}>
        <strong style={{ fontSize: "var(--fm-font-size-sm)" }}>Spin-Wave Model</strong>
        <Badge variant="warning">ANALYTIC MODEL</Badge>
      </div>

      {/* Native <select> for 6+ peer-reviewed spin-wave models (Modern Web Guidance forms) */}
      <label style={{ display: "grid", gap: 4, fontSize: "var(--fm-font-size-xs)" }}>
        <span style={{ color: "var(--fm-text-muted)", fontWeight: 600 }}>Analytical Model</span>
        <select
          aria-label="Spin-wave dispersion analytical model"
          className="fm-analysis-plots__select"
          style={{ maxWidth: "100%", width: "100%" }}
          value={material.model}
          onChange={(e) => dispersionModuleStore.setModel(e.target.value as DispersionModelId)}
        >
          {DISPERSION_MODEL_CATALOG.map((m) => (
            <option key={m.id} value={m.id}>
              {m.name}
            </option>
          ))}
        </select>
      </label>

      <div
        style={{
          display: "grid",
          gap: 3,
          padding: "var(--fm-space-2)",
          border: "1px solid var(--fm-border-subtle)",
          borderRadius: "var(--fm-radius-md)",
          background: "var(--fm-bg-surface)",
          fontSize: "var(--fm-font-size-2xs)",
          color: "var(--fm-text-secondary)",
        }}
      >
        <span style={{ fontFamily: "var(--fm-font-symbol)", fontStyle: "italic", color: "var(--fm-text-primary)" }}>
          {modelMeta.equationSummary}
        </span>
        <span>{modelMeta.validityRegime}</span>
        <span style={{ color: "var(--fm-text-muted)" }}>{modelMeta.citation}</span>
      </div>

      {/* Material Preset Quick-Fill */}
      <label style={{ display: "grid", gap: 4, fontSize: "var(--fm-font-size-xs)" }}>
        <span style={{ color: "var(--fm-text-muted)", fontWeight: 600 }}>Material Preset</span>
        <select
          aria-label="Material benchmark preset"
          className="fm-analysis-plots__select"
          style={{ maxWidth: "100%", width: "100%" }}
          value={presetSelection}
          onChange={(e) => {
            const id = e.target.value as DispersionMaterialPresetId;
            setPresetSelection(id);
            if (id) dispersionModuleStore.applyPreset(id);
          }}
        >
          <option value="">Custom parameters…</option>
          {DISPERSION_MATERIAL_PRESETS.map((p) => (
            <option key={p.id} value={p.id}>
              {p.label}
            </option>
          ))}
        </select>
      </label>

      <label style={{ display: "flex", alignItems: "center", justifyContent: "space-between", fontSize: "var(--fm-font-size-xs)" }}>
        <span>Show ANALYTIC MODEL surface</span>
        <Switch
          checked={analyticOverlayEnabled}
          onCheckedChange={(checked) => analysisContext.setAnalyticOverlayEnabled(checked)}
          aria-label="Toggle ANALYTIC MODEL overlay"
        />
      </label>

      {material.model !== "saf_bilayer" && (
        <SegmentedControl<DispersionUiRegime>
          aria-label="Dispersion k-space regime"
          options={[
            { label: "DE/BV", value: "dipolar_de_bv" },
            { label: "Exchange", value: "exchange_wide" },
            { label: "OOP", value: "oop_fvmsw" },
          ]}
          value={uiRegime}
          onValueChange={(next) => dispersionModuleStore.setUiRegime(next)}
        />
      )}

      {/* OOP unsaturated warning & 1-click saturate action */}
      {isOop && !eq.isSaturated && material.model !== "saf_bilayer" && (
        <div
          role="status"
          style={{
            display: "grid",
            gap: 6,
            padding: "var(--fm-space-2)",
            border: "1px solid var(--fm-warning)",
            borderRadius: "var(--fm-radius-md)",
            fontSize: "var(--fm-font-size-2xs)",
            color: "var(--fm-warning-text)",
          }}
        >
          <span>
            Below OOP saturation: μ₀H₀ ({formatScientificNumber(material.H0_mT, 0, "mT")}) ≤ μ₀M_eff (
            {formatScientificNumber(eq.mu0Meff_T * 1e3, 0, "mT")}). Equilibrium tilt θ_M ={" "}
            {formatScientificNumber(eq.thetaMDeg, 1, "°")}.
          </span>
          <Button
            size="sm"
            variant="secondary"
            onClick={() =>
              dispersionModuleStore.patchMaterial({
                H0_mT: Math.max(50, Math.ceil(eq.mu0Meff_T * 1e3 + 150)),
              })
            }
          >
            Set μ₀H₀ = {Math.max(50, Math.ceil(eq.mu0Meff_T * 1e3 + 150))} mT (Saturated)
          </Button>
        </div>
      )}

      {/* Core Magnetic & Geometric Parameters */}
      <div style={{ display: "grid", gridTemplateColumns: "1fr 1fr", gap: "var(--fm-space-2)", fontSize: "var(--fm-font-size-xs)" }}>
        <label style={{ display: "grid", gap: 4 }}>
          <span>{material.model === "saf_bilayer" ? "M_s1 (kA/m)" : "M_s (kA/m)"}</span>
          <Input
            type="number"
            min={1}
            value={Math.round(material.Ms / 1e3)}
            onChange={(e) => {
              const v = Number(e.target.value);
              if (Number.isFinite(v) && v > 0) dispersionModuleStore.patchMaterial({ Ms: v * 1e3 });
            }}
          />
        </label>
        <label style={{ display: "grid", gap: 4 }}>
          <span>{material.model === "saf_bilayer" ? "A_ex1 (pJ/m)" : "A_ex (pJ/m)"}</span>
          <Input
            type="number"
            min={0}
            step="0.5"
            disabled={material.model === "damon_eshbach"}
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
            min={0}
            step="5"
            value={material.H0_mT}
            onChange={(e) => updateNum("H0_mT", e.target.value, 0)}
          />
        </label>
        <label style={{ display: "grid", gap: 4 }}>
          <span>{material.model === "saf_bilayer" ? "d₁ (nm)" : "Thickness d (nm)"}</span>
          <Input
            type="number"
            min={0.5}
            step="2"
            disabled={material.model === "herring_kittel"}
            value={material.d_nm}
            onChange={(e) => updateNum("d_nm", e.target.value, 0.5)}
          />
        </label>
        <label style={{ display: "grid", gap: 4 }}>
          <span>μ₀H_k∥ (mT)</span>
          <Input
            type="number"
            step="2"
            value={material.Hk_inplane_mT}
            onChange={(e) => updateNum("Hk_inplane_mT", e.target.value)}
          />
        </label>
        <label style={{ display: "grid", gap: 4 }}>
          <span>K_u⊥ (kJ/m³)</span>
          <Input
            type="number"
            step="10"
            value={material.Ku_perp_kJpm3}
            onChange={(e) => updateNum("Ku_perp_kJpm3", e.target.value)}
          />
        </label>
        {modelMeta.supportsObliqueTilt && (
          <label style={{ display: "grid", gap: 4 }}>
            <span>θ_H (deg)</span>
            <Input
              type="number"
              min={0}
              max={90}
              step={5}
              value={material.theta_H_deg}
              onChange={(e) => {
                const v = Number(e.target.value);
                if (Number.isFinite(v)) {
                  dispersionModuleStore.patchMaterial({ theta_H_deg: Math.max(0, Math.min(90, v)) });
                }
              }}
            />
          </label>
        )}
        <label style={{ display: "grid", gap: 4 }}>
          <span>γ/2π (GHz/T)</span>
          <Input
            type="number"
            min={1}
            step="0.05"
            value={material.gamma ?? 28.02495}
            onChange={(e) => updateNum("gamma", e.target.value, 1)}
          />
        </label>
        <label style={{ display: "grid", gap: 4 }}>
          <span>Gilbert α</span>
          <Input
            type="number"
            min={0.00001}
            step="0.001"
            value={material.alpha}
            onChange={(e) => updateNum("alpha", e.target.value, 1e-5)}
          />
        </label>
        {modelMeta.supportsDmi && (
          <>
            <label style={{ display: "grid", gap: 4 }}>
              <span>D_int (mJ/m²)</span>
              <Input
                type="number"
                step="0.1"
                value={material.D_int_mJpm2}
                onChange={(e) => updateNum("D_int_mJpm2", e.target.value)}
              />
            </label>
            {material.model !== "saf_bilayer" && (
              <label style={{ display: "grid", gap: 4 }}>
                <span>D_bulk (mJ/m²)</span>
                <Input
                  type="number"
                  step="0.1"
                  value={material.D_bulk_mJpm2}
                  onChange={(e) => updateNum("D_bulk_mJpm2", e.target.value)}
                />
              </label>
            )}
          </>
        )}
      </div>

      {/* Surface Pinning (Rado–Weertman) & Subband Controls */}
      {modelMeta.supportsPinning && (
        <div style={{ display: "grid", gap: "var(--fm-space-2)", fontSize: "var(--fm-font-size-xs)" }}>
          <span style={{ color: "var(--fm-text-muted)", fontWeight: 600 }}>
            Surface Pinning (Rado–Weertman)
          </span>
          <SegmentedControl<SurfacePinningMode>
            aria-label="Surface spin pinning boundary condition"
            options={[
              { label: "Unpinned", value: "unpinned" },
              { label: "Partial", value: "partial" },
              { label: "Pinned", value: "pinned" },
            ]}
            value={material.pinningMode}
            onValueChange={(pinningMode) => dispersionModuleStore.patchMaterial({ pinningMode })}
          />
          <div style={{ display: "grid", gridTemplateColumns: "1fr 1fr", gap: "var(--fm-space-2)" }}>
            {material.pinningMode === "partial" && (
              <label style={{ display: "grid", gap: 4 }}>
                <span>K_s (mJ/m²)</span>
                <Input
                  type="number"
                  min={0}
                  step="0.1"
                  value={material.Ks_surf_mJpm2}
                  onChange={(e) => updateNum("Ks_surf_mJpm2", e.target.value, 0)}
                />
              </label>
            )}
            <label style={{ display: "grid", gap: 4 }}>
              <span>Mode Index n</span>
              <Input
                type="number"
                min={0}
                max={4}
                step={1}
                value={material.subbandIndex}
                onChange={(e) => {
                  const v = Math.max(0, Math.min(4, Math.round(Number(e.target.value))));
                  if (Number.isFinite(v)) dispersionModuleStore.patchMaterial({ subbandIndex: v });
                }}
              />
            </label>
          </div>
        </div>
      )}

      {/* Multi-Mode Hybridization Matrix Controls */}
      {modelMeta.supportsMultiMode && (
        <div style={{ display: "grid", gridTemplateColumns: "1fr 1fr", gap: "var(--fm-space-2)", fontSize: "var(--fm-font-size-xs)" }}>
          <label style={{ display: "grid", gap: 4 }}>
            <span>Basis Modes N</span>
            <Input
              type="number"
              min={2}
              max={6}
              step={1}
              value={material.matrixModeCount}
              onChange={(e) => {
                const v = Math.max(2, Math.min(6, Math.round(Number(e.target.value))));
                if (Number.isFinite(v)) dispersionModuleStore.patchMaterial({ matrixModeCount: v });
              }}
            />
          </label>
          <label style={{ display: "grid", gap: 4 }}>
            <span>Branch Index n</span>
            <Input
              type="number"
              min={0}
              max={Math.max(0, material.matrixModeCount - 1)}
              step={1}
              value={material.subbandIndex}
              onChange={(e) => {
                const v = Math.max(0, Math.min(material.matrixModeCount - 1, Math.round(Number(e.target.value))));
                if (Number.isFinite(v)) dispersionModuleStore.patchMaterial({ subbandIndex: v });
              }}
            />
          </label>
        </div>
      )}

      {/* Gallardo (2019) SAF / Coupled Bilayer Parameters */}
      {modelMeta.supportsSaf && (
        <div
          style={{
            display: "grid",
            gap: "var(--fm-space-2)",
            padding: "var(--fm-space-2)",
            border: "1px solid var(--fm-border-default)",
            borderRadius: "var(--fm-radius-md)",
            background: "var(--fm-bg-surface)",
            fontSize: "var(--fm-font-size-xs)",
          }}
        >
          <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between" }}>
            <strong>Bilayer / SAF Coupling</strong>
            {safEq && <Badge variant="secondary">{safEq.stateLabel}</Badge>}
          </div>
          <SegmentedControl<SafBranchSelection>
            aria-label="SAF primary branch"
            options={[
              { label: "Acoustic", value: "acoustic" },
              { label: "Optical", value: "optical" },
            ]}
            value={material.saf.branch}
            onValueChange={(branch) => dispersionModuleStore.patchSaf({ branch })}
          />
          <div style={{ display: "grid", gridTemplateColumns: "1fr 1fr", gap: "var(--fm-space-2)" }}>
            <label style={{ display: "grid", gap: 4 }}>
              <span>M_s2 (kA/m)</span>
              <Input
                type="number"
                min={1}
                value={Math.round(material.saf.Ms2 / 1e3)}
                onChange={(e) => {
                  const v = Number(e.target.value);
                  if (Number.isFinite(v) && v > 0) dispersionModuleStore.patchSaf({ Ms2: v * 1e3 });
                }}
              />
            </label>
            <label style={{ display: "grid", gap: 4 }}>
              <span>A_ex2 (pJ/m)</span>
              <Input
                type="number"
                min={0}
                step="0.5"
                value={Number((material.saf.Aex2 * 1e12).toFixed(2))}
                onChange={(e) => {
                  const v = Number(e.target.value);
                  if (Number.isFinite(v) && v >= 0) dispersionModuleStore.patchSaf({ Aex2: v * 1e-12 });
                }}
              />
            </label>
            <label style={{ display: "grid", gap: 4 }}>
              <span>d₂ (nm)</span>
              <Input
                type="number"
                min={0.5}
                step="1"
                value={material.saf.d2_nm}
                onChange={(e) => updateSafNum("d2_nm", e.target.value, 0.5)}
              />
            </label>
            <label style={{ display: "grid", gap: 4 }}>
              <span>Spacer t_s (nm)</span>
              <Input
                type="number"
                min={0.1}
                step="0.2"
                value={material.saf.ts_nm}
                onChange={(e) => updateSafNum("ts_nm", e.target.value, 0.1)}
              />
            </label>
            <label style={{ display: "grid", gap: 4 }}>
              <span>J₁ (mJ/m²)</span>
              <Input
                type="number"
                step="0.1"
                value={material.saf.J1_mJpm2}
                onChange={(e) => updateSafNum("J1_mJpm2", e.target.value)}
              />
            </label>
            <label style={{ display: "grid", gap: 4 }}>
              <span>J₂ (mJ/m²)</span>
              <Input
                type="number"
                step="0.05"
                value={material.saf.J2_mJpm2}
                onChange={(e) => updateSafNum("J2_mJpm2", e.target.value)}
              />
            </label>
            <label style={{ display: "grid", gap: 4 }}>
              <span>μ₀H_k2 (mT)</span>
              <Input
                type="number"
                step="1"
                value={material.saf.Hk2_mT}
                onChange={(e) => updateSafNum("Hk2_mT", e.target.value)}
              />
            </label>
          </div>
          {safEq && (
            <div style={{ fontSize: "var(--fm-font-size-2xs)", color: "var(--fm-text-muted)", fontVariantNumeric: "tabular-nums" }}>
              Equilibrium: φ₁ = {formatScientificNumber(safEq.phi1Deg, 1, "°")}, φ₂ ={" "}
              {formatScientificNumber(safEq.phi2Deg, 1, "°")} · μ₀H_sat ={" "}
              {formatScientificNumber(safEq.Hsat_mT, 1, "mT")}
            </div>
          )}
        </div>
      )}

      {/* Derived Equilibrium Summary */}
      {material.model !== "saf_bilayer" && (
        <div
          style={{
            display: "grid",
            gridTemplateColumns: "1fr 1fr",
            gap: 4,
            padding: "var(--fm-space-2)",
            border: "1px solid var(--fm-border-subtle)",
            borderRadius: "var(--fm-radius-md)",
            fontSize: "var(--fm-font-size-2xs)",
            fontVariantNumeric: "tabular-nums",
            color: "var(--fm-text-muted)",
          }}
        >
          <span>μ₀M_eff = {formatScientificNumber(eq.mu0Meff_T * 1e3, 1, "mT")}</span>
          <span>θ_M = {formatScientificNumber(eq.thetaMDeg, 1, "°")}</span>
          <span>μ₀H_int = {formatScientificNumber(eq.Hint_T * 1e3, 1, "mT")}</span>
          <span>λ_ex = {formatScientificNumber(Math.sqrt((2 * Math.max(0, material.Aex)) / (4e-7 * Math.PI * material.Ms * material.Ms)) * 1e9, 2, "nm")}</span>
        </div>
      )}

      {material.model !== "herring_kittel" && (
        <label style={{ display: "flex", alignItems: "center", justifyContent: "space-between", fontSize: "var(--fm-font-size-xs)" }}>
          <span>{secondaryToggleLabel}</span>
          <Switch
            checked={showPssw}
            onCheckedChange={(checked) => dispersionModuleStore.patchState({ showPssw: checked })}
          />
        </label>
      )}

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
  const showSignedVg = useDispersionSelector((s) => s.showSignedVg);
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
        <span>Signed 1D v_g (shows BV v_g &lt; 0)</span>
        <Switch
          checked={showSignedVg}
          onCheckedChange={(v) => dispersionModuleStore.patchState({ showSignedVg: v })}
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
        <span>Non-reciprocity f(−k) ghost</span>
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
          <span>
            v_g = ({formatScientificNumber(selectedPoint.grad.vgZKmPerS, 2)},{" "}
            {formatScientificNumber(selectedPoint.grad.vgYKmPerS, 2)}) km/s
          </span>
          <span>|v_g| = {formatScientificNumber(selectedPoint.grad.vgMagKmPerS, 2, "km/s")}</span>
          <span>Walk-off ψ = {formatScientificNumber(selectedPoint.grad.walkoffDeg, 1, "°")}</span>
          <span>κ_IFC = {formatScientificNumber(selectedPoint.grad.kappaIfc, 3, "μm/rad")}</span>
        </div>
      )}
    </div>
  );
}

function DispersionModeToolPanel(_props: AnalyzeModulePanelProps): JSX.Element {
  const analysisContext = useAnalysisContextStore();
  const activeField = useAnalysisContextSelector((s) => s.activeResultFieldRef);
  const spatialViz = useAnalysisContextSelector((s) => s.spatialVisualization);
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
        onValueChange={(next) => analysisContext.setSplitMode(next)}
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
            value={spatialViz.plane}
            onValueChange={(plane) => {
              analysisContext.patchSpatialVisualization({ plane });
              analysisContext.setActiveResultFieldRef({ ...activeField, plane });
            }}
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
      <div
        style={{
          display: "grid",
          gap: "var(--fm-space-2)",
          padding: "var(--fm-space-2)",
          border: "1px solid var(--fm-border-default)",
          borderRadius: "var(--fm-radius-md)",
          background: "var(--fm-bg-surface)",
        }}
      >
        <strong style={{ fontSize: "var(--fm-font-size-xs)" }}>3D &amp; 2D Plot Export</strong>
        <p style={{ margin: 0, fontSize: "var(--fm-font-size-2xs)", color: "var(--fm-text-muted)" }}>
          Export the 3D dispersion surface as a 2D PNG (1×/2×/4×, optional transparent background) or a 3D mesh (GLB, glTF, VTK / ParaView).
        </p>
        <div style={{ display: "grid", gap: "var(--fm-space-1)" }}>
          <Button
            size="sm"
            variant="primary"
            onClick={() => dispersionModuleStore.openExportDialog("3d", "3d")}
          >
            <Box aria-hidden="true" size={13} />
            Export 3D Model (GLB, glTF, VTK)…
          </Button>
          <Button
            size="sm"
            variant="secondary"
            onClick={() => dispersionModuleStore.openExportDialog("3d", "png")}
          >
            <Camera aria-hidden="true" size={13} />
            Export 3D Plot as PNG…
          </Button>
          <Button
            size="sm"
            variant="secondary"
            onClick={() => dispersionModuleStore.openExportDialog("ifc-2d", "png")}
          >
            <Camera aria-hidden="true" size={13} />
            Export 2D IFC as PNG…
          </Button>
        </div>
      </div>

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
    label: "Model & Params",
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
