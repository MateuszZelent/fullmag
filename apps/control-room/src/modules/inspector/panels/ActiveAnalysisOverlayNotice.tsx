"use client";

import { Sparkles } from "lucide-react";
import { useCallback } from "react";

import { useKernel } from "@/kernel/KernelContext";
import type { SelectionRef } from "@/kernel/selection/selectionTypes";
import type { AnalysisFieldOverlayState } from "@/kernel/visualization/AnalysisFieldOverlayController";
import type { VisualizationTargetRef } from "@/kernel/visualization/ObjectVisualizationController";
import { Button } from "@/shared/ui/Button";

type ModeVisualizationRef = Extract<SelectionRef, { type: "mode-visualization" }>;

function objectIdFromVisualizationTarget(
  target: VisualizationTargetRef,
): string | null {
  if (target.kind !== "object") return null;
  const raw = target.id.startsWith("object:")
    ? target.id.slice("object:".length)
    : target.id;
  return raw.trim().length > 0 ? raw : null;
}

export function buildModeVisualizationSelectionFromOverlay(
  objectId: string,
  overlay: AnalysisFieldOverlayState,
): {
  readonly kind: "object.mode_visualization";
  readonly label: string;
  readonly nodeId: string;
  readonly objectId: string;
  readonly ref: ModeVisualizationRef;
} | null {
  if (overlay.source !== "eigen-mode" && overlay.source !== "frequency-response") {
    return null;
  }
  const nodeId = `model:object:${objectId}:visualization:mode-visualization`;
  const provenance = overlay.provenance;
  const ref: ModeVisualizationRef = {
    ...(provenance?.runId ? { analysisRunId: provenance.runId } : {}),
    ...(provenance?.stageId ? { analysisStageId: provenance.stageId } : {}),
    ...(provenance?.artifactRevision !== undefined
      ? { artifactRevision: provenance.artifactRevision }
      : {}),
    ...(provenance?.equilibriumId ? { equilibriumId: provenance.equilibriumId } : {}),
    fieldId: overlay.fieldId,
    ...(overlay.frequencyIndex !== undefined
      ? { frequencyIndex: overlay.frequencyIndex }
      : {}),
    ...(overlay.frequencyHz !== undefined ? { frequencyHz: overlay.frequencyHz } : {}),
    kind: "object.mode_visualization",
    ...(provenance?.kContextKind ? { kContextKind: provenance.kContextKind } : {}),
    ...(provenance?.normalization ? { normalization: provenance.normalization } : {}),
    ...(overlay.kPathCoordinateRadPerM !== undefined
      ? { kPathCoordinateRadPerM: overlay.kPathCoordinateRadPerM }
      : {}),
    ...(overlay.modeIndex !== undefined ? { modeIndex: overlay.modeIndex } : {}),
    nodeId,
    objectId,
    ...(provenance?.resourceRef ? { resourceRef: provenance.resourceRef } : {}),
    ...(provenance?.representation
      ? { representation: provenance.representation }
      : {}),
    ...(overlay.sampleIndex !== undefined ? { sampleIndex: overlay.sampleIndex } : {}),
    source: overlay.source,
    ...(provenance?.studyProduct ? { studyProduct: provenance.studyProduct } : {}),
    type: "mode-visualization",
    ...(overlay.query.view ? { view: overlay.query.view } : {}),
    visualizationTargetId: `mode:${objectId}:${overlay.source}:${overlay.fieldId}`,
    ...(overlay.wavevectorKf ? { wavevectorKf: overlay.wavevectorKf } : {}),
  };
  return {
    kind: "object.mode_visualization",
    label: overlay.label,
    nodeId,
    objectId,
    ref,
  };
}

export function ActiveAnalysisOverlayNotice({
  ownerId,
  shownAnalysisField,
  target,
}: {
  readonly ownerId: string;
  readonly shownAnalysisField: AnalysisFieldOverlayState | null;
  readonly target: VisualizationTargetRef;
}) {
  const { selection } = useKernel();
  const objectId = objectIdFromVisualizationTarget(target);
  const modeSelection =
    ownerId !== "object.mode_visualization" &&
    objectId !== null &&
    shownAnalysisField !== null
      ? buildModeVisualizationSelectionFromOverlay(objectId, shownAnalysisField)
      : null;

  const openModeVisualization = useCallback(() => {
    if (!modeSelection) return;
    selection.set(modeSelection, "inspector");
  }, [modeSelection, selection]);

  if (!modeSelection || !shownAnalysisField) return null;

  return (
    <div
      className="fm-inspector-notice"
      data-notice-id="active-analysis-overlay"
      data-slot="inspector-notice"
      data-tone="info"
      role="status"
    >
      <Sparkles
        aria-hidden="true"
        className="fm-inspector-notice__icon"
        size={16}
      />
      <div className="fm-inspector-notice__body">
        <p className="fm-inspector-notice__title">Active 3D mode overlay</p>
        <p className="fm-inspector-notice__text">
          {shownAnalysisField.label} is active on this object. Open mode
          controls to adjust complex representation, harmonic phase, and
          animation playback.
        </p>
        <div className="fm-inspector-notice__actions">
          <Button
            data-target-node-id={modeSelection.nodeId}
            size="sm"
            type="button"
            variant="secondary"
            onClick={openModeVisualization}
          >
            Mode phase &amp; animation →
          </Button>
        </div>
      </div>
    </div>
  );
}
