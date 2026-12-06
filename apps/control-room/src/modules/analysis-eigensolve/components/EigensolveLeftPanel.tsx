"use client";

import { useEffect, useState, type JSX } from "react";

import {
  analysisContextStore,
  derivedDatasetRegistry,
  useAnalysisContextSelector,
  type AnalyzeModulePanelProps,
} from "@/kernel/analysis";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";
import { SegmentedControl } from "@/shared/ui/SegmentedControl";
import { eigensolveBulkModeLoader } from "../bulkModeLoader";
import {
  formatEigenNumber,
  resolveEigensolveBundle,
  selectEigenModeIntoContext,
  type EigenModeSortKey,
} from "../eigensolveModel";
import { eigensolveModuleStore, useEigensolveSelector } from "../eigensolveStore";
import { useEigensolveSessionSync } from "../useEigensolveSessionSync";

const SORT_OPTIONS: readonly { label: string; accessibleLabel: string; value: EigenModeSortKey }[] = [
  { label: "f", accessibleLabel: "Sort by frequency f", value: "frequency" },
  { label: "η", accessibleLabel: "Sort by RF coupling efficiency eta", value: "eta" },
  { label: "Vₑ", accessibleLabel: "Sort by effective mode volume ratio V_eff/V", value: "veff" },
  { label: "αₑ", accessibleLabel: "Sort by effective damping alpha_eff", value: "alpha_eff" },
];

export function EigensolveLeftPanel(_props: AnalyzeModulePanelProps): JSX.Element {
  useEigensolveSessionSync();
  const activeSource = useAnalysisContextSelector((s) => s.activeSource);
  const activeDerivedDatasetId = useAnalysisContextSelector((s) => s.activeDerivedDatasetId);
  const [, setRev] = useState(0);

  useEffect(() => {
    const unsubReg = derivedDatasetRegistry.subscribe(() => setRev((n) => n + 1));
    const unsubLru = eigensolveBulkModeLoader.subscribe(() => setRev((n) => n + 1));
    return () => {
      unsubReg();
      unsubLru();
    };
  }, []);

  const sortBy = useEigensolveSelector((s) => s.sortBy);
  const selectedModeId = useEigensolveSelector((s) => s.selectedModeId);
  const allowClientStiffnessEstimate = useEigensolveSelector((s) => s.allowClientStiffnessEstimate);
  const material = useEigensolveSelector((s) => s.material);
  const nativeModes = useEigensolveSelector((s) => s.nativeModes);

  const scopedNativeModes =
    activeSource && nativeModes.sourceId === activeSource.id ? nativeModes.modes : undefined;
  const nativeStatus =
    activeSource && nativeModes.sourceId === activeSource.id ? nativeModes.status : "idle";
  const nativeError =
    activeSource && nativeModes.sourceId === activeSource.id ? nativeModes.error : null;

  const bundle = resolveEigensolveBundle({
    activeSource,
    activeDerivedDatasetId,
    registry: derivedDatasetRegistry,
    loader: eigensolveBulkModeLoader,
    sortBy,
    selectedModeId,
    allowClientStiffnessEstimate,
    material,
    ...(scopedNativeModes && scopedNativeModes.length > 0
      ? { explicitModes: scopedNativeModes }
      : {}),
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
      <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between" }}>
        <strong style={{ fontSize: "var(--fm-font-size-sm)" }}>Eigenmode Spectrum</strong>
        <Badge variant="secondary">{bundle.sortedModes.length}</Badge>
      </div>

      <SegmentedControl
        aria-label="Sort mode list"
        options={SORT_OPTIONS}
        value={sortBy}
        onValueChange={(next) => eigensolveModuleStore.patchState({ sortBy: next })}
      />

      <div style={{ display: "flex", flexDirection: "column", gap: 4, fontVariantNumeric: "tabular-nums" }}>
        {bundle.sortedModes.length === 0 ? (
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
                : "No eigenmode dataset loaded for the current source."}
          </p>
        ) : (
          bundle.sortedModes.map((mode) => {
            const active = bundle.selectedMode?.id === mode.id;
            return (
              <Button
                key={mode.id}
                size="sm"
                variant={active ? "primary" : "ghost"}
                aria-pressed={active}
                onClick={() => {
                  eigensolveModuleStore.patchState({ selectedModeId: mode.id });
                  selectEigenModeIntoContext(mode, analysisContextStore);
                }}
                style={{ justifyContent: "space-between", width: "100%", fontSize: "var(--fm-font-size-xs)" }}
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
                <span>{formatEigenNumber(mode.frequencyGHz, 2, "GHz")}</span>
              </Button>
            );
          })
        )}
      </div>
    </div>
  );
}
