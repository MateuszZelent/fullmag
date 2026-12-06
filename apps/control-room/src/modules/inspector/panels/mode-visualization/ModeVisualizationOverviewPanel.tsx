"use client";

import { ExternalLink, Layers, SlidersHorizontal } from "lucide-react";
import { useCallback, useMemo } from "react";

import {
  buildActiveStudySourceId,
  OPEN_ANALYZE_FOR_SOURCE_COMMAND_ID,
  useAnalysisContextSelector,
  type ActiveResultFieldPlane,
  type ActiveResultFieldRef,
} from "@/kernel/analysis";
import { createCommandContext } from "@/kernel/commands/commandContext";
import { useKernel } from "@/kernel/KernelContext";
import type { ModeScalarRepresentation } from "@/shared/domain/analysis/modeDiagnostics";
import { Button } from "@/shared/ui/Button";
import { SegmentedControl } from "@/shared/ui/SegmentedControl";
import { Slider } from "@/shared/ui/Slider";
import { Switch } from "@/shared/ui/Switch";

import type { InspectorPanelProps } from "../../inspectorTypes";
import { ModeVisualizationViewControls } from "../ModeVisualizationInspectorPanel";
import {
  VisualizationTargetInspectorPanel,
  type VisualizationInspectorOwner,
} from "../ObjectVisualizationPanel";
import { InspectorGroup } from "../../primitives/InspectorGroup";
import { InspectorPropertyRow } from "../../primitives/InspectorPropertyRow";
import { ModeVisualizationBreadcrumbs } from "./ModeVisualizationBreadcrumbs";
import {
  modeVisualizationSelectionLabel,
  modeVisualizationSelectionRef,
  modeVisualizationSourceLabel,
} from "./ModeVisualizationOverviewPanel.model";

const REPRESENTATION_OPTIONS: ReadonlyArray<{
  readonly label: string;
  readonly value: ModeScalarRepresentation;
}> = [
  { label: "|m̃|", value: "amplitude" },
  { label: "Phase φ", value: "phase" },
  { label: "Phasor", value: "phasor" },
  { label: "Chirality", value: "chirality" },
];

const PLANE_OPTIONS: ReadonlyArray<{
  readonly label: string;
  readonly value: ActiveResultFieldPlane;
}> = [
  { label: "XY", value: "xy" },
  { label: "XZ", value: "xz" },
  { label: "YZ", value: "yz" },
];

export function ModeVisualizationOverviewPanel({
  selection,
}: InspectorPanelProps) {
  const target = modeVisualizationSelectionRef(selection);
  const kernel = useKernel();
  const activeResultFieldRef = useAnalysisContextSelector(
    (state) => state.activeResultFieldRef,
    { store: kernel.analysisContext },
  );
  const activeSource = useAnalysisContextSelector(
    (state) => state.activeSource,
    { store: kernel.analysisContext },
  );

  const fallbackSessionId = kernel.api?.getActiveSessionId?.() ?? "current";
  const fallbackApiBaseUrl = kernel.api?.getBaseUrl?.() ?? null;
  const fallbackActiveStudyId = buildActiveStudySourceId({
    apiBaseUrl: fallbackApiBaseUrl,
    sessionId: fallbackSessionId,
    sessionScopeKey: kernel.api?.getSessionScopeKey?.() ?? null,
    runId: "current",
  });

  const effectiveFieldRef = useMemo<ActiveResultFieldRef | null>(() => {
    if (activeResultFieldRef) return activeResultFieldRef;
    if (!target) return null;
    return {
      id: `${target.source}:${target.fieldId}`,
      sourceId: activeSource?.id ?? fallbackActiveStudyId,
      sourceKind:
        target.source === "eigen-mode" ? "eigen-mode" : "frequency-response",
      discretization: activeSource && "discretization" in activeSource && activeSource.discretization === "fem" ? "fem" : "fdm",
      label: selection.label ?? modeVisualizationSelectionLabel(target),
      fieldId: target.fieldId,
      sampleIndex: target.sampleIndex,
      modeIndex: target.modeIndex,
      frequencyIndex: target.frequencyIndex,
      representation: "phasor",
      showNodes: true,
      showArrows: false,
      plane: "xy",
      sliceFraction: 0.5,
    };
  }, [activeResultFieldRef, activeSource, fallbackActiveStudyId, selection.label, target]);

  const patchActiveFieldRef = useCallback(
    (patch: Partial<ActiveResultFieldRef>) => {
      if (!kernel.analysisContext || !effectiveFieldRef) return;
      kernel.analysisContext.setActiveResultFieldRef({
        ...effectiveFieldRef,
        ...patch,
      });
    },
    [effectiveFieldRef, kernel.analysisContext],
  );

  const openInAnalyzeSpatial = useCallback(() => {
    if (!kernel.analysisContext) {
      kernel.layout.setActiveViewportMainModule("analysis-plots");
      return;
    }
    if (effectiveFieldRef) {
      kernel.analysisContext.setActiveResultFieldRef(effectiveFieldRef);
    }
    const source = activeSource ?? {
      kind: "active-study" as const,
      id: fallbackActiveStudyId,
      sessionId: fallbackSessionId,
      runId: "current",
      status: "completed" as const,
      label: "Active study",
    };
    const moduleId =
      target?.source === "frequency-response"
        ? ("analysis.resonance" as const)
        : ("analysis.eigensolve" as const);
    void kernel.commands.execute(
      OPEN_ANALYZE_FOR_SOURCE_COMMAND_ID,
      createCommandContext("inspector", kernel, {
        input: {
          source,
          moduleId,
          viewSurface: "analyze-3d",
          splitMode: "split-3d",
        },
        sourceDetail: "object.mode_visualization",
      }),
    );
  }, [activeSource, effectiveFieldRef, fallbackActiveStudyId, fallbackSessionId, kernel, target?.source]);

  // A mode is a quantity on the magnetic object, so the Inspector keeps
  // VisualizationTargetInspectorPanel (spec 32 §12) and binds spatial display
  // state canonically to AnalysisContextStore.activeResultFieldRef (Call A).
  const owner: VisualizationInspectorOwner = {
    actionSummary:
      "Canonical Analyze 2D/3D mode representation, phase, slice plane, and object display",
    capabilityDescription: target
      ? `${modeVisualizationSourceLabel(target)} field bound to Analyze Studio SpatialModeViewerPane.`
      : "Published frequency-domain mode bound to Analyze Studio SpatialModeViewerPane.",
    id: "object.mode_visualization",
    targetLabel: target
      ? modeVisualizationSelectionLabel(target)
      : (effectiveFieldRef?.label ?? "Mode field"),
    title: "Mode visualization",
  };
  const isModesCollectionOverview =
    selection.ref?.type === "frequency-domain" &&
    selection.ref.kind === "results.eigen.modes.visualization";

  const representation = effectiveFieldRef?.representation ?? "phasor";
  const plane = effectiveFieldRef?.plane ?? "xy";
  const sliceFraction = effectiveFieldRef?.sliceFraction ?? 0.5;
  const showNodes = effectiveFieldRef?.showNodes ?? true;
  const showArrows = effectiveFieldRef?.showArrows ?? false;

  return (
    <>
      <ModeVisualizationBreadcrumbs selection={selection} />
      <VisualizationTargetInspectorPanel owner={owner} selection={selection}>
        <InspectorGroup
          icon={<Layers aria-hidden="true" size={16} strokeWidth={1.75} />}
          summary={effectiveFieldRef ? `${representation} · ${plane.toUpperCase()}` : "Unbound"}
          title="Analyze Spatial Mode (Canvas2D 2D/3D)"
          variant="nav"
        >
          <InspectorPropertyRow label="Representation">
            <SegmentedControl
              aria-label="Analyze mode representation"
              disabled={!effectiveFieldRef}
              options={REPRESENTATION_OPTIONS.map((opt) => ({
                label: opt.label,
                value: opt.value,
              }))}
              value={representation}
              onValueChange={(value) =>
                patchActiveFieldRef({
                  representation: value as ModeScalarRepresentation,
                })
              }
            />
          </InspectorPropertyRow>
          <InspectorPropertyRow label="Slice plane">
            <SegmentedControl
              aria-label="Analyze mode slice plane"
              disabled={!effectiveFieldRef}
              options={PLANE_OPTIONS.map((opt) => ({
                label: opt.label,
                value: opt.value,
              }))}
              value={plane}
              onValueChange={(value) =>
                patchActiveFieldRef({ plane: value as ActiveResultFieldPlane })
              }
            />
          </InspectorPropertyRow>
          <InspectorPropertyRow
            label="Slice position"
            unit={`${Math.round(sliceFraction * 100)}%`}
          >
            <Slider
              aria-label="Analyze mode slice position"
              disabled={!effectiveFieldRef}
              max={1}
              min={0}
              step={0.05}
              value={[sliceFraction]}
              valueText={(v) => `${Math.round(v * 100)}%`}
              onValueChange={(vals) =>
                patchActiveFieldRef({ sliceFraction: vals[0] ?? 0.5 })
              }
            />
          </InspectorPropertyRow>
          <InspectorPropertyRow label="Nodal lines">
            <Switch
              aria-label="Show mode nodal lines"
              checked={showNodes}
              disabled={!effectiveFieldRef}
              onCheckedChange={(checked) =>
                patchActiveFieldRef({ showNodes: checked })
              }
            />
          </InspectorPropertyRow>
          <InspectorPropertyRow label="Precession arrows">
            <Switch
              aria-label="Show mode precession arrows"
              checked={showArrows}
              disabled={!effectiveFieldRef}
              onCheckedChange={(checked) =>
                patchActiveFieldRef({ showArrows: checked })
              }
            />
          </InspectorPropertyRow>
          <div className="pt-1">
            <Button
              size="sm"
              type="button"
              variant="secondary"
              onClick={openInAnalyzeSpatial}
            >
              <ExternalLink aria-hidden="true" size={13} />
              <span>Open in Analyze 3D</span>
            </Button>
          </div>
        </InspectorGroup>
        <InspectorGroup
          icon={
            <SlidersHorizontal aria-hidden="true" size={16} strokeWidth={1.75} />
          }
          title="Phase & Harmonic Clock"
          variant="nav"
        >
          <ModeVisualizationViewControls selection={selection} />
        </InspectorGroup>
        {isModesCollectionOverview ? (
          <p className="text-xs text-fm-muted" role="note">
            Shared mode-collection preset: switching the active eigenmode keeps
            Analyze spatial representation, plane, and colormap settings intact.
          </p>
        ) : null}
      </VisualizationTargetInspectorPanel>
    </>
  );
}
