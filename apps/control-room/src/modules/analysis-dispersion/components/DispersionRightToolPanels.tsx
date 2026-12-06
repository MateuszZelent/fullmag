"use client";

import { useContext, useState, type JSX } from "react";
import { Box, Camera, Compass, Download, Layers, RefreshCw, Sliders } from "lucide-react";

import { KernelContext } from "@/kernel/KernelContext";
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
import { NumericDraftInput } from "@/shared/ui/NumericDraftInput";
import { SegmentedControl } from "@/shared/ui/SegmentedControl";
import { Slider } from "@/shared/ui/Slider";
import { Switch } from "@/shared/ui/Switch";
import {
  DISPERSION_MATERIAL_PRESETS,
  extractDispersionMaterialFromScene,
  formatScientificNumber,
  generateDispersionPythonSnippet,
  resolveDispersionBundle,
  resolveWaveguideConfinement,
  type DispersionMaterialPresetId,
  type DispersionUiRegime,
  type WaveguideHintMode,
} from "../dispersionModel";
import { dispersionModuleStore, useDispersionSelector } from "../dispersionStore";
import { derivedDatasetRegistry } from "@/kernel/analysis";

function DispersionKsToolPanel(_props: AnalyzeModulePanelProps): JSX.Element {
  const analysisContext = useAnalysisContextStore();
  const kernel = useContext(KernelContext);
  const uiRegime = useDispersionSelector((s) => s.uiRegime);
  const material = useDispersionSelector((s) => s.material);
  const showPssw = useDispersionSelector((s) => s.showPssw);
  const showKittelFmr = useDispersionSelector((s) => s.showKittelFmr);
  const showTransverseSubbands = useDispersionSelector((s) => s.showTransverseSubbands);
  const pathKind = useDispersionSelector((s) => s.pathKind);
  const syncedStudySummary = useDispersionSelector((s) => s.syncedStudySummary);
  const showBaseIfcs = useDispersionSelector((s) => s.showBaseIfcs);
  const [syncingStudy, setSyncingStudy] = useState(false);
  const analyticOverlayEnabled = useAnalysisContextSelector((s) => s.analyticOverlayEnabled);
  const activeDerivedDatasetId = useAnalysisContextSelector((s) => s.activeDerivedDatasetId);
  const activeDataset = activeDerivedDatasetId
    ? derivedDatasetRegistry.get(activeDerivedDatasetId)
    : null;
  const isSimulated2D = activeDataset?.datasetKind === "dsf_3d" || activeDataset?.datasetKind === "dispersion_2d_ifc";
  const [presetSelection, setPresetSelection] = useState<string>("");

  const modelMeta = getDispersionModelMetadata(material.model);
  const isOop = uiRegime === "oop_fvmsw" || material.theta_H_deg >= 89.5;
  const waveguide = resolveWaveguideConfinement(material, pathKind);
  const eq = solveSmitBeljersEquilibrium(
    waveguide.active ? waveguide.internalField_mT : material.H0_mT,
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

  const commitNum = (field: keyof typeof material, val: number | null, minVal?: number) => {
    if (val !== null && Number.isFinite(val) && (minVal == null || val >= minVal)) {
      setPresetSelection("");
      dispersionModuleStore.patchMaterial({ [field]: val });
    }
  };

  const updateSafNum = (field: keyof typeof material.saf, raw: string, minVal?: number) => {
    const val = Number(raw);
    if (Number.isFinite(val) && (minVal == null || val >= minVal)) {
      setPresetSelection("");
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
        <Badge variant={isSimulated2D ? "accent" : "warning"}>
          {isSimulated2D ? "SIMULATED 2D" : "ANALYTIC MODEL"}
        </Badge>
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

      {/* Material Preset Quick-Fill & Active Study Sync */}
      <div style={{ display: "grid", gap: 6 }}>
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
        {kernel && typeof kernel.api?.model?.scene === "function" ? (
          <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: "var(--fm-space-2)", flexWrap: "wrap" }}>
            <Button
              type="button"
              size="sm"
              variant="secondary"
              disabled={syncingStudy}
              onClick={() => {
                setSyncingStudy(true);
                void kernel.api.model
                  .scene()
                  .then((scene) => {
                    const extracted = extractDispersionMaterialFromScene(scene);
                    if (extracted) {
                      setPresetSelection("");
                      dispersionModuleStore.syncMaterialFromStudy(
                        extracted.patch,
                        extracted.summary,
                        true,
                      );
                    }
                  })
                  .catch(() => {
                    // No active live session in standalone file/folder mode
                  })
                  .finally(() => setSyncingStudy(false));
              }}
              style={{ minBlockSize: 26, gap: 4 }}
            >
              <RefreshCw size={12} aria-hidden="true" />
              {syncingStudy ? "Syncing…" : "Sync from Study"}
            </Button>
            {syncedStudySummary ? (
              <span
                style={{
                  fontSize: "var(--fm-font-size-2xs)",
                  color: "var(--fm-text-muted)",
                  overflow: "hidden",
                  textOverflow: "ellipsis",
                }}
                title={syncedStudySummary}
              >
                {syncedStudySummary}
              </span>
            ) : null}
          </div>
        ) : null}
      </div>

      <label style={{ display: "flex", alignItems: "center", justifyContent: "space-between", fontSize: "var(--fm-font-size-xs)" }}>
        <span>Show ANALYTIC MODEL overlay</span>
        <Switch
          checked={analyticOverlayEnabled}
          onCheckedChange={(checked) => analysisContext.setAnalyticOverlayEnabled(checked)}
          aria-label="Toggle ANALYTIC MODEL overlay"
        />
      </label>

      <label style={{ display: "flex", alignItems: "center", justifyContent: "space-between", fontSize: "var(--fm-font-size-xs)" }}>
        <span>Show Kittel FMR (f₀) line</span>
        <Switch
          checked={showKittelFmr}
          onCheckedChange={(checked) => dispersionModuleStore.patchState({ showKittelFmr: checked })}
          aria-label="Toggle Kittel FMR line"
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
      <div style={{ display: "grid", gridTemplateColumns: "minmax(0, 1fr) minmax(0, 1fr)", gap: "var(--fm-space-2)", fontSize: "var(--fm-font-size-xs)" }}>
        <label style={{ display: "grid", gap: 4, minWidth: 0 }}>
          <span>{material.model === "saf_bilayer" ? "M_s1 (kA/m)" : "M_s (kA/m)"}</span>
          <NumericDraftInput
            min={1}
            value={Math.round(material.Ms / 1e3)}
            onCommit={(v) => {
              if (v !== null && v > 0) {
                setPresetSelection("");
                dispersionModuleStore.patchMaterial({ Ms: v * 1e3 });
              }
            }}
          />
        </label>
        <label style={{ display: "grid", gap: 4, minWidth: 0 }}>
          <span>{material.model === "saf_bilayer" ? "A_ex1 (pJ/m)" : "A_ex (pJ/m)"}</span>
          <NumericDraftInput
            min={0}
            disabled={material.model === "damon_eshbach"}
            formatValue={(v) => String(Number(v.toFixed(2)))}
            value={material.Aex * 1e12}
            onCommit={(v) => {
              if (v !== null && v >= 0) {
                setPresetSelection("");
                dispersionModuleStore.patchMaterial({ Aex: v * 1e-12 });
              }
            }}
          />
        </label>
        <label style={{ display: "grid", gap: 4, minWidth: 0 }}>
          <span>μ₀H₀ (mT)</span>
          <NumericDraftInput
            min={0}
            value={material.H0_mT}
            onCommit={(v) => commitNum("H0_mT", v, 0)}
          />
        </label>
        <label style={{ display: "grid", gap: 4, minWidth: 0 }}>
          <span>{material.model === "saf_bilayer" ? "d₁ (nm)" : "Thickness d (nm)"}</span>
          <NumericDraftInput
            min={0.5}
            disabled={material.model === "herring_kittel"}
            value={material.d_nm}
            onCommit={(v) => commitNum("d_nm", v, 0.5)}
          />
        </label>
        <label style={{ display: "grid", gap: 4, minWidth: 0 }}>
          <span>μ₀H_k∥ (mT)</span>
          <NumericDraftInput
            value={material.Hk_inplane_mT}
            onCommit={(v) => commitNum("Hk_inplane_mT", v)}
          />
        </label>
        <label style={{ display: "grid", gap: 4, minWidth: 0 }}>
          <span>K_u⊥ (kJ/m³)</span>
          <NumericDraftInput
            value={material.Ku_perp_kJpm3}
            onCommit={(v) => commitNum("Ku_perp_kJpm3", v)}
          />
        </label>
        {modelMeta.supportsObliqueTilt && (
          <label style={{ display: "grid", gap: 4, minWidth: 0 }}>
            <span>θ_H (deg)</span>
            <NumericDraftInput
              min={0}
              max={90}
              value={material.theta_H_deg}
              onCommit={(v) => {
                if (v !== null) {
                  setPresetSelection("");
                  dispersionModuleStore.patchMaterial({ theta_H_deg: Math.max(0, Math.min(90, v)) });
                }
              }}
            />
          </label>
        )}
        <label style={{ display: "grid", gap: 4, minWidth: 0 }}>
          <span>γ/2π (GHz/T)</span>
          <NumericDraftInput
            min={1}
            value={material.gamma ?? 28.02495}
            onCommit={(v) => commitNum("gamma", v, 1)}
          />
        </label>
        <label style={{ display: "grid", gap: 4, minWidth: 0 }}>
          <span>Gilbert α</span>
          <NumericDraftInput
            min={0.00001}
            value={material.alpha}
            onCommit={(v) => commitNum("alpha", v, 1e-5)}
          />
        </label>
        {modelMeta.supportsDmi && (
          <>
            <label style={{ display: "grid", gap: 4, minWidth: 0 }}>
              <span>D_int (mJ/m²)</span>
              <NumericDraftInput
                value={material.D_int_mJpm2}
                onCommit={(v) => commitNum("D_int_mJpm2", v)}
              />
            </label>
            {material.model !== "saf_bilayer" && (
              <label style={{ display: "grid", gap: 4, minWidth: 0 }}>
                <span>D_bulk (mJ/m²)</span>
                <NumericDraftInput
                  value={material.D_bulk_mJpm2}
                  onCommit={(v) => commitNum("D_bulk_mJpm2", v)}
                />
              </label>
            )}
          </>
        )}
      </div>

      {/* 2D Waveguide Confinement (finite strip width w, demagnetizing internal field B_int, transverse modes n_y = 0, 2, 4, optional FDM Δx) */}
      {material.model !== "herring_kittel" && (
        <div
          style={{
            display: "grid",
            gap: "var(--fm-space-2)",
            padding: "var(--fm-space-2)",
            border: "1px solid var(--fm-border-subtle)",
            borderRadius: "var(--fm-radius-md)",
            background: "var(--fm-bg-surface)",
            fontSize: "var(--fm-font-size-xs)",
          }}
        >
          <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: "var(--fm-space-2)" }}>
            <strong style={{ fontSize: "var(--fm-font-size-xs)" }}>Waveguide 2D Strip</strong>
            <Badge variant={waveguide.active ? "accent" : "secondary"}>
              {waveguide.active ? `w = ${formatScientificNumber(waveguide.widthNm!, 0, "nm")}` : "∞ Film"}
            </Badge>
          </div>
          <div style={{ display: "grid", gridTemplateColumns: "minmax(0, 1fr) minmax(0, 1fr)", gap: "var(--fm-space-2)" }}>
            <label style={{ display: "grid", gap: 4, minWidth: 0 }}>
              <span>Width w (nm)</span>
              <NumericDraftInput
                allowEmpty
                min={0}
                placeholder="∞ (film)"
                aria-label="Waveguide width w in nanometers"
                value={material.waveguideWidthNm}
                onCommit={(v) => {
                  setPresetSelection("");
                  dispersionModuleStore.patchMaterial({
                    waveguideWidthNm: v != null && v > 0 ? v : null,
                  });
                }}
              />
            </label>
            <label style={{ display: "grid", gap: 4, minWidth: 0 }}>
              <span>FDM Δx (nm)</span>
              <NumericDraftInput
                allowEmpty
                min={0}
                placeholder="Cont."
                aria-label="FDM lattice spacing dx in nanometers"
                value={material.fdmCellSizeNm ?? null}
                onCommit={(v) => {
                  setPresetSelection("");
                  dispersionModuleStore.patchMaterial({
                    fdmCellSizeNm: v != null && v > 0 ? v : undefined,
                  });
                }}
              />
            </label>
          </div>

          {waveguide.active && (
            <>
              <div style={{ display: "grid", gap: 4 }}>
                <span style={{ color: "var(--fm-text-muted)", fontSize: "var(--fm-font-size-2xs)" }}>
                  Internal Field μ₀H_int
                </span>
                <SegmentedControl<WaveguideHintMode>
                  aria-label="Waveguide internal field mode"
                  columns={2}
                  options={[
                    { label: "Auto Demag", value: "auto_demag" },
                    { label: "Custom B_int", value: "custom" },
                  ]}
                  value={material.waveguideHintMode}
                  onValueChange={(mode) => {
                    dispersionModuleStore.patchMaterial({
                      waveguideHintMode: mode,
                      waveguideHint_mT:
                        mode === "custom" && material.waveguideHint_mT == null
                          ? Number(waveguide.internalField_mT.toFixed(2))
                          : material.waveguideHint_mT,
                    });
                  }}
                />
              </div>

              {material.waveguideHintMode === "custom" && (
                <label style={{ display: "grid", gap: 4, minWidth: 0 }}>
                  <span>μ₀H_int (mT)</span>
                  <NumericDraftInput
                    min={0}
                    aria-label="Custom waveguide internal field in mT"
                    value={material.waveguideHint_mT ?? Number(waveguide.internalField_mT.toFixed(2))}
                    onCommit={(v) => {
                      if (v !== null && v >= 0) {
                        dispersionModuleStore.patchMaterial({ waveguideHint_mT: v });
                      }
                    }}
                  />
                </label>
              )}

              <div
                style={{
                  display: "grid",
                  gridTemplateColumns: "1fr 1fr",
                  gap: 4,
                  fontSize: "var(--fm-font-size-2xs)",
                  fontVariantNumeric: "tabular-nums",
                  color: "var(--fm-text-muted)",
                }}
              >
                <span>B_demag = {formatScientificNumber(waveguide.demagField_mT, 1, "mT")}</span>
                <span>μ₀H_int = {formatScientificNumber(waveguide.internalField_mT, 1, "mT")}</span>
                <span>w_eff = {formatScientificNumber(waveguide.effectiveWidthNm!, 1, "nm")}</span>
                <span>k_⊥0 = {formatScientificNumber(waveguide.kPerpFundamentalRadPerUm, 1, "rad/μm")}</span>
              </div>

              <label style={{ display: "flex", alignItems: "center", justifyContent: "space-between", fontSize: "var(--fm-font-size-xs)" }}>
                <span>Transverse modes n_y = 2, 4</span>
                <Switch
                  checked={showTransverseSubbands}
                  onCheckedChange={(checked) =>
                    dispersionModuleStore.patchState({ showTransverseSubbands: checked })
                  }
                  aria-label="Toggle transverse waveguide modes n_y equals 2 and 4"
                />
              </label>
            </>
          )}
        </div>
      )}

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
          <div style={{ display: "grid", gridTemplateColumns: "minmax(0, 1fr) minmax(0, 1fr)", gap: "var(--fm-space-2)" }}>
            {material.pinningMode === "partial" && (
              <label style={{ display: "grid", gap: 4 }}>
                <span>K_s (mJ/m²)</span>
                <NumericDraftInput
                  min={0}
                  value={material.Ks_surf_mJpm2}
                  onCommit={(v) => {
                    if (v !== null) {
                      setPresetSelection("custom");
                      dispersionModuleStore.patchMaterial({ Ks_surf_mJpm2: v });
                    }
                  }}
                />
              </label>
            )}
            <label style={{ display: "grid", gap: 4 }}>
              <span>Mode Index n</span>
              <NumericDraftInput
                integer
                max={4}
                min={0}
                value={material.subbandIndex}
                onCommit={(v) => {
                  if (v !== null) {
                    setPresetSelection("custom");
                    dispersionModuleStore.patchMaterial({ subbandIndex: v });
                  }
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
  const ridgeSnrThresholdDb = useDispersionSelector((s) => s.ridgeSnrThresholdDb);
  const suppressRidgeCutoffArtifacts = useDispersionSelector((s) => s.suppressRidgeCutoffArtifacts);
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
        <span style={{ fontSize: "var(--fm-font-size-xs)", color: "var(--fm-text-muted)" }}>
          Sim Ridge SNR Floor
        </span>
        <SegmentedControl<string>
          aria-label="Simulated ridge SNR threshold"
          columns={4}
          options={[
            { label: "Off", value: "off" },
            { label: "−40 dB", value: "-40" },
            { label: "−30 dB", value: "-30" },
            { label: "−20 dB", value: "-20" },
          ]}
          value={ridgeSnrThresholdDb === null ? "off" : String(ridgeSnrThresholdDb)}
          onValueChange={(next) =>
            dispersionModuleStore.patchState({
              ridgeSnrThresholdDb: next === "off" ? null : Number(next),
            })
          }
        />
      </div>

      <label style={{ display: "flex", alignItems: "center", justifyContent: "space-between", fontSize: "var(--fm-font-size-xs)" }}>
        <span>Mask sinc-cutoff / DC artifact lines</span>
        <Switch
          checked={suppressRidgeCutoffArtifacts}
          onCheckedChange={(v) =>
            dispersionModuleStore.patchState({ suppressRidgeCutoffArtifacts: v })
          }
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
  const state = useDispersionSelector((s) => s);
  const activeSource = useAnalysisContextSelector((s) => s.activeSource);
  const activeDerivedDatasetId = useAnalysisContextSelector((s) => s.activeDerivedDatasetId);
  const analyticOverlayEnabled = useAnalysisContextSelector((s) => s.analyticOverlayEnabled);
  const [copyMessage, setCopyMessage] = useState<string | null>(null);

  const bundle = resolveDispersionBundle({
    activeSource,
    activeDerivedDatasetId,
    registry: derivedDatasetRegistry,
    material: state.material,
    uiRegime: state.uiRegime,
    analyticOverlayEnabled,
    showPssw: state.showPssw,
    f0GHz: state.f0GHz,
    pathKind: state.pathKind,
    angleDeg: state.angleDeg,
  });
  const effectiveF0GHz = state.f0GHz ?? bundle.defaultF0GHz;
  const snippet = generateDispersionPythonSnippet(
    state.material,
    state.uiRegime,
    effectiveF0GHz,
    state.pathKind,
  );

  const handleCopy = async () => {
    try {
      if (typeof navigator !== "undefined" && navigator.clipboard?.writeText) {
        await navigator.clipboard.writeText(snippet);
        setCopyMessage("Copied Python dispersion script to clipboard.");
        setTimeout(() => setCopyMessage(null), 1800);
        return;
      }
    } catch {
      // Clipboard denied
    }
    setCopyMessage("Clipboard unavailable in this browser context.");
    setTimeout(() => setCopyMessage(null), 2200);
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
        <Button size="sm" variant="secondary" onClick={() => void handleCopy()}>
          {copyMessage ? "Copied" : "Copy Python"}
        </Button>
      </div>
      {copyMessage ? (
        <div role="status" aria-live="polite" style={{ fontSize: "var(--fm-font-size-2xs)", color: "var(--fm-text-secondary)" }}>
          {copyMessage}
        </div>
      ) : null}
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
