"use client";

import { useContext, useEffect, useState, type JSX } from "react";
import { Atom, Download, GitCompare, Layers } from "lucide-react";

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
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";
import { NumericDraftInput } from "@/shared/ui/NumericDraftInput";
import { SegmentedControl } from "@/shared/ui/SegmentedControl";
import { Switch } from "@/shared/ui/Switch";
import { eigensolveBulkModeLoader } from "../bulkModeLoader";
import {
  formatEigenNumber,
  generateEigensolvePythonSnippet,
  resolveEigensolveBundle,
  type StiffnessDisplayUnit,
} from "../eigensolveModel";
import {
  eigensolveModuleStore,
  resolveEigensolveSelectionForOwner,
  resolveEigensolveSourceKeys,
  useEigensolveApiScope,
  useEigensolveSelector,
} from "../eigensolveStore";
import { useEigensolveSessionSync } from "../useEigensolveSessionSync";

function ModeStiffnessToolPanel(_props: AnalyzeModulePanelProps): JSX.Element {
  useEigensolveSessionSync({ syncMaterial: true });
  const stiffnessUnit = useEigensolveSelector((s) => s.stiffnessUnit);
  const allowClientStiffnessEstimate = useEigensolveSelector((s) => s.allowClientStiffnessEstimate);
  const material = useEigensolveSelector((s) => s.material);

  return (
    <div style={{ display: "grid", gap: "var(--fm-space-3)", padding: "var(--fm-space-3)", minInlineSize: 0 }}>
      <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between" }}>
        <strong style={{ fontSize: "var(--fm-font-size-sm)" }}>Mode &amp; Stiffness</strong>
        <Badge variant={allowClientStiffnessEstimate ? "warning" : "secondary"}>
          {allowClientStiffnessEstimate ? "SHAPE DIAGNOSTICS" : "SOLVER ONLY"}
        </Badge>
      </div>

      <SegmentedControl<StiffnessDisplayUnit>
        aria-label="Stiffness display unit"
        options={[
          { label: "GHz", value: "GHz" },
          { label: "mT", value: "mT" },
        ]}
        value={stiffnessUnit}
        onValueChange={(next) => eigensolveModuleStore.patchState({ stiffnessUnit: next })}
      />

      <label style={{ display: "flex", alignItems: "center", justifyContent: "space-between", fontSize: "var(--fm-font-size-xs)" }}>
        <span>Show dimensionless shape diagnostics</span>
        <Switch
          aria-label="Show dimensionless shape diagnostics"
          checked={allowClientStiffnessEstimate}
          onCheckedChange={(v) => eigensolveModuleStore.patchState({ allowClientStiffnessEstimate: v })}
        />
      </label>

      <div style={{ display: "grid", gridTemplateColumns: "minmax(0, 1fr) minmax(0, 1fr)", gap: "var(--fm-space-2)", fontSize: "var(--fm-font-size-xs)" }}>
        <label style={{ display: "grid", gap: 4, minWidth: 0 }}>
          <span>Gilbert α</span>
          <NumericDraftInput
            min={1e-6}
            value={material.alpha}
            onCommit={(v) => {
              if (v !== null && v > 0) eigensolveModuleStore.patchMaterial({ alpha: v });
            }}
          />
        </label>
        <label style={{ display: "grid", gap: 4, minWidth: 0 }}>
          <span>γ/2π (GHz/T)</span>
          <NumericDraftInput
            min={1}
            value={material.gamma ?? 28.02495}
            onCommit={(v) => {
              if (v !== null && v > 0) eigensolveModuleStore.patchMaterial({ gamma: v });
            }}
          />
        </label>
      </div>
      <p style={{ margin: 0, fontSize: "var(--fm-font-size-2xs)", color: "var(--fm-text-muted)" }}>
        α drives Verba–Körber effective damping α_eff &amp; lifetime τ_ν; γ/2π converts stiffness bars between GHz and mT. Eigenfrequencies come directly from the loaded run.
      </p>
    </div>
  );
}

function OverlapCompareToolPanel(_props: AnalyzeModulePanelProps): JSX.Element {
  const kernel = useContext(KernelContext);
  const kernelApi = kernel?.api;
  const activeSource = useAnalysisContextSelector((s) => s.activeSource);
  const focusDatasetId = useAnalysisContextSelector((s) => s.focus?.datasetId ?? null);
  const focusStageId = useAnalysisContextSelector((s) => s.focus?.stageId ?? null);
  const { activeSessionId, activeSessionScopeKey } = useEigensolveApiScope(kernelApi);
  const { pinnedSourceId: scopedSourceKey } = resolveEigensolveSourceKeys({
    activeSourceId: activeSource?.id ?? null,
    api: kernelApi,
    activeSessionId,
    activeSessionScopeKey,
    focusDatasetId,
    focusStageId,
  });
  const maxModesCap = useEigensolveSelector((s) => s.maxModesCap);
  const maxBytesCap = useEigensolveSelector((s) => s.maxBytesCap);
  const selectionOwnerKey = useEigensolveSelector((s) => s.selectionOwnerKey);
  const rawSelectedModeId = useEigensolveSelector((s) => s.selectedModeId);
  const rawComparePairIds = useEigensolveSelector((s) => s.comparePairIds);
  const { comparePairIds } = resolveEigensolveSelectionForOwner(
    {
      selectionOwnerKey,
      selectedModeId: rawSelectedModeId,
      comparePairIds: rawComparePairIds,
    },
    scopedSourceKey,
  );
  const [, setStatsRev] = useState(0);
  useEffect(() => eigensolveBulkModeLoader.subscribe(() => setStatsRev((n) => n + 1)), []);
  const stats = eigensolveBulkModeLoader.stats();

  return (
    <div style={{ display: "grid", gap: "var(--fm-space-3)", padding: "var(--fm-space-3)", minInlineSize: 0 }}>
      <strong style={{ fontSize: "var(--fm-font-size-sm)" }}>Mode Overlap &amp; A/B Cache</strong>

      <div style={{ display: "grid", gridTemplateColumns: "minmax(0, 1fr) minmax(0, 1fr)", gap: "var(--fm-space-2)", fontSize: "var(--fm-font-size-xs)" }}>
        <label style={{ display: "grid", gap: 4, minWidth: 0 }}>
          <span>Max Modes Cap</span>
          <NumericDraftInput
            integer
            min={2}
            max={128}
            value={maxModesCap}
            onCommit={(v) => {
              if (v !== null && v >= 2) {
                eigensolveModuleStore.patchState({ maxModesCap: Math.floor(v) });
                eigensolveBulkModeLoader.configureCaps({ maxModes: Math.floor(v) });
              }
            }}
          />
        </label>
        <label style={{ display: "grid", gap: 4, minWidth: 0 }}>
          <span>Max Memory (MiB)</span>
          <NumericDraftInput
            integer
            min={4}
            max={2048}
            value={Math.round(maxBytesCap / (1024 * 1024))}
            onCommit={(v) => {
              if (v !== null && v >= 4) {
                const bytes = Math.floor(v) * 1024 * 1024;
                eigensolveModuleStore.patchState({ maxBytesCap: bytes });
                eigensolveBulkModeLoader.configureCaps({ maxBytes: bytes });
              }
            }}
          />
        </label>
      </div>

      <div style={{ fontSize: "var(--fm-font-size-xs)", color: "var(--fm-text-muted)", fontVariantNumeric: "tabular-nums" }}>
        Cached vectors: {stats.entryCount} / {stats.maxModes} (
        {formatEigenNumber(stats.usedBytes / (1024 * 1024), 2, "MiB")})
      </div>

      {comparePairIds && (
        <div style={{ fontSize: "var(--fm-font-size-xs)" }}>
          Active Compare A vs B: <strong>{comparePairIds[0]}</strong> ↔ <strong>{comparePairIds[1]}</strong>
        </div>
      )}

      <Button
        size="sm"
        variant="secondary"
        onClick={() => {
          eigensolveBulkModeLoader.clear();
          eigensolveModuleStore.cancelBulkLoadTransfer(scopedSourceKey);
          eigensolveModuleStore.patchState({ bulkLoadProgress: null });
        }}
      >
        Evict Cached Mode Vectors
      </Button>
    </div>
  );
}

function EigensolveModeToolPanel(_props: AnalyzeModulePanelProps): JSX.Element {
  const analysisContext = useAnalysisContextStore();
  const activeField = useAnalysisContextSelector((s) => s.activeResultFieldRef);
  const spatialViz = useAnalysisContextSelector((s) => s.spatialVisualization);
  const splitMode = useAnalysisContextSelector((s) => s.splitMode);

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

      {activeField ? (
        <div style={{ display: "grid", gap: "var(--fm-space-2)", fontSize: "var(--fm-font-size-xs)" }}>
          <div>Active Mode: {activeField.label}</div>
          <SegmentedControl<ModeScalarRepresentation>
            aria-label="Mode scalar representation"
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
          <label style={{ display: "flex", alignItems: "center", justifyContent: "space-between" }}>
            <span>Nodal lines</span>
            <Switch
              aria-label="Show nodal lines"
              checked={spatialViz.showContours}
              onCheckedChange={(showNodes) => {
                analysisContext.patchSpatialVisualization({ showContours: showNodes });
                analysisContext.setActiveResultFieldRef({ ...activeField, showNodes });
              }}
            />
          </label>
          <label style={{ display: "flex", alignItems: "center", justifyContent: "space-between" }}>
            <span>Precession arrows</span>
            <Switch
              aria-label="Show precession arrows"
              checked={spatialViz.showArrows}
              onCheckedChange={(showArrows) => {
                analysisContext.patchSpatialVisualization({ showArrows });
                analysisContext.setActiveResultFieldRef({ ...activeField, showArrows });
              }}
            />
          </label>
        </div>
      ) : (
        <p style={{ margin: 0, fontSize: "var(--fm-font-size-xs)", color: "var(--fm-text-muted)" }}>
          Click any mode thumbnail to inspect its 2D/3D spatial eigenmode profile.
        </p>
      )}
    </div>
  );
}

function EigensolveExportToolPanel(_props: AnalyzeModulePanelProps): JSX.Element {
  const kernel = useContext(KernelContext);
  const kernelApi = kernel?.api;
  const derivedRegistry = useDerivedDatasetRegistry();
  const activeSource = useAnalysisContextSelector((s) => s.activeSource);
  const activeDerivedDatasetId = useAnalysisContextSelector((s) => s.activeDerivedDatasetId);
  const { activeSessionId, activeSessionScopeKey } = useEigensolveApiScope(kernelApi);
  const sortBy = useEigensolveSelector((s) => s.sortBy);
  const selectionOwnerKey = useEigensolveSelector((s) => s.selectionOwnerKey);
  const rawSelectedModeId = useEigensolveSelector((s) => s.selectedModeId);
  const rawComparePairIds = useEigensolveSelector((s) => s.comparePairIds);
  const allowClientStiffnessEstimate = useEigensolveSelector((s) => s.allowClientStiffnessEstimate);
  const material = useEigensolveSelector((s) => s.material);
  const maxModesCap = useEigensolveSelector((s) => s.maxModesCap);
  const maxBytesCap = useEigensolveSelector((s) => s.maxBytesCap);
  const nativeModes = useEigensolveSelector((s) => s.nativeModes);
  const [, setRegistryRev] = useState(0);
  const [copyMessage, setCopyMessage] = useState<string | null>(null);

  useEffect(() => derivedRegistry.subscribe(() => setRegistryRev((n) => n + 1)), [derivedRegistry]);

  const focusDatasetId = useAnalysisContextSelector((s) => s.focus?.datasetId ?? null);
  const focusStageId = useAnalysisContextSelector((s) => s.focus?.stageId ?? null);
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

  const bundle = resolveEigensolveBundle({
    activeSource,
    activeDerivedDatasetId,
    registry: derivedRegistry,
    loader: eigensolveBulkModeLoader,
    sortBy,
    selectedModeId,
    allowClientStiffnessEstimate,
    material,
    api: kernelApi,
    ...(activeSessionScopeKey ? { cacheScope: { sessionScopeKey: activeSessionScopeKey } } : {}),
    ...(scopedNativeModes && scopedNativeModes.length > 0
      ? { explicitModes: scopedNativeModes }
      : {}),
  });

  const snippet = generateEigensolvePythonSnippet(
    bundle.selectedMode,
    maxModesCap,
    maxBytesCap,
  );

  const handleCopy = async () => {
    try {
      if (typeof navigator !== "undefined" && navigator.clipboard?.writeText) {
        await navigator.clipboard.writeText(snippet);
        setCopyMessage("Copied Python eigensolve script to clipboard.");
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

export const EIGENSOLVE_RIGHT_TOOL_PANELS: readonly AnalyzeRightToolPanelDescriptor[] = [
  {
    id: "mode-stiffness",
    label: "Mode & Stiffness",
    icon: Atom,
    Component: ModeStiffnessToolPanel,
  },
  {
    id: "overlap-ab",
    label: "Overlap & A/B",
    icon: GitCompare,
    Component: OverlapCompareToolPanel,
  },
  {
    id: "mode-2d-3d",
    label: "2D/3D Mode",
    icon: Layers,
    Component: EigensolveModeToolPanel,
  },
  {
    id: "export-python",
    label: "Export & Python",
    icon: Download,
    Component: EigensolveExportToolPanel,
  },
];
