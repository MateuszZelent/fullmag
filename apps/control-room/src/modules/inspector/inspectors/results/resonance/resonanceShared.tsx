"use client";

import { Activity, ExternalLink, Waves } from "lucide-react";
import { useCallback, useContext } from "react";

import {
  buildActiveStudySourceId,
  OPEN_ANALYZE_FOR_SOURCE_COMMAND_ID,
  type AnalysisFocus,
  type AnalysisSource,
  type AnalyzeModuleId,
  type AnalyzeSplitMode,
  type AnalyzeViewSurface,
} from "@/kernel/analysis";
import { createCommandContext } from "@/kernel/commands/commandContext";
import { KernelContext } from "@/kernel/KernelContext";
import type { KernelApi } from "@/kernel/types";
import type { Selection } from "@/kernel/selection/selectionTypes";
import type { EigenDispersionPoint } from "@/shared/domain/analysis/frequencyDomainChartModels";
import { Button } from "@/shared/ui/Button";
import type { InspectorRowSpec, InspectorSpec } from "../../../template";

export interface ReadOnlySpectralResultDraft {
  phaseDeg: number;
  animateMode: boolean;
  animationSpeedHz: number;
  amplitudeScale: number;
  displayObservable: string;
}

export const DEFAULT_SPECTRAL_RESULT_DRAFT: ReadOnlySpectralResultDraft = {
  phaseDeg: 0,
  animateMode: false,
  animationSpeedHz: 1,
  amplitudeScale: 0.15,
  displayObservable: "amplitude",
};

const DISPERSION_POINT_KINDS = new Set([
  "results.dispersion.modal.relation",
  "results.dispersion.modal.branches",
  "results.dispersion.modal.mode_at_k",
  "results.eigen.dispersion",
]);

export function copyCsvText(csv: string): void {
  void navigator.clipboard?.writeText(csv).catch(() => undefined);
}

export function downloadTextFile(
  filename: string,
  content: string,
  mimeType = "text/csv;charset=utf-8",
): void {
  if (
    typeof document !== "undefined" &&
    typeof URL !== "undefined" &&
    typeof URL.createObjectURL === "function"
  ) {
    const blob = new Blob([content], { type: mimeType });
    const url = URL.createObjectURL(blob);
    const link = document.createElement("a");
    link.href = url;
    link.download = filename;
    link.rel = "noopener";
    document.body.appendChild(link);
    link.click();
    link.remove();
    URL.revokeObjectURL(url);
  }
  copyCsvText(content);
}

export function hasOverlayDisplayOverrides(
  kernel: KernelApi | null,
): boolean {
  const snap = kernel?.analysisFieldOverlay?.getSnapshot?.() ?? null;
  if (!snap) return false;
  const phase =
    typeof snap.visualizationPhaseRad === "number"
      ? snap.visualizationPhaseRad
      : 0;
  return Math.abs(phase) > 1e-6 || Boolean(snap.animation?.animatePhase);
}

export function frequencyDomainRef(selection: Selection) {
  return selection.ref?.type === "frequency-domain" ? selection.ref : null;
}

const OMITTED_STATUS_FACET_RE = /^(?:unavail\w*|unkn\w*|n\/a)$/i;

export function buildRefProvenanceRows(
  selection: Selection,
): InspectorRowSpec<ReadOnlySpectralResultDraft>[] {
  const ref = frequencyDomainRef(selection);
  if (!ref) return [];
  return [
    ...(ref.availability && !OMITTED_STATUS_FACET_RE.test(ref.availability.trim())
      ? [
          {
            type: "readonly" as const,
            label: "Availability",
            format: () => ref.availability!,
          },
        ]
      : []),
    ...(ref.executionState && !OMITTED_STATUS_FACET_RE.test(ref.executionState.trim())
      ? [
          {
            type: "readonly" as const,
            label: "Execution state",
            format: () => ref.executionState!,
          },
        ]
      : []),
    ...(ref.resourceState && !OMITTED_STATUS_FACET_RE.test(ref.resourceState.trim())
      ? [
          {
            type: "readonly" as const,
            label: "Resource state",
            format: () => ref.resourceState!,
          },
        ]
      : []),
    ...(ref.studyProduct
      ? [
          {
            type: "readonly" as const,
            label: "Study product",
            format: () => ref.studyProduct!,
          },
        ]
      : []),
    ...(ref.kContextKind
      ? [
          {
            type: "readonly" as const,
            label: "k context",
            format: () => ref.kContextKind!,
          },
        ]
      : []),
    ...(ref.analysisRunId
      ? [
          {
            type: "readonly" as const,
            label: "Run",
            mono: true,
            format: () => ref.analysisRunId!,
          },
        ]
      : []),
    ...(ref.analysisStageId
      ? [
          {
            type: "readonly" as const,
            label: "Stage",
            mono: true,
            format: () => ref.analysisStageId!,
          },
        ]
      : []),
    ...(ref.equilibriumId
      ? [
          {
            type: "readonly" as const,
            label: "Equilibrium",
            mono: true,
            format: () => ref.equilibriumId!,
          },
        ]
      : []),
    ...(ref.normalization
      ? [
          {
            type: "readonly" as const,
            label: "Normalization",
            mono: true,
            format: () => ref.normalization!,
          },
        ]
      : []),
    ...(ref.artifactRevision != null
      ? [
          {
            type: "readonly" as const,
            label: "Artifact revision",
            mono: true,
            format: () => String(ref.artifactRevision),
          },
        ]
      : []),
    ...(ref.resourceRef
      ? [
          {
            type: "readonly" as const,
            label: "Resource",
            mono: true,
            format: () => ref.resourceRef!,
          },
        ]
      : []),
    ...(ref.contractGap
      ? [
          {
            type: "readonly" as const,
            label: "Contract gap",
            format: () => ref.contractGap!,
          },
        ]
      : []),
  ];
}

export function resolveSelectedDispersionPoint(
  selection: Selection,
  points: readonly EigenDispersionPoint[],
): EigenDispersionPoint | null {
  if (!selection.kind || !DISPERSION_POINT_KINDS.has(selection.kind)) return null;
  const ref = selection.ref?.type === "frequency-domain" ? selection.ref : null;
  if (ref?.sampleIndex == null || ref.modeIndex == null) return null;
  return (
    points.find(
      (pt) =>
        pt.sampleIndex === ref.sampleIndex && pt.rawModeIndex === ref.modeIndex,
    ) ?? null
  );
}

export function estimateGroupVelocityMPerS(
  points: readonly EigenDispersionPoint[],
  target: EigenDispersionPoint,
): number | null {
  const branchPts = points
    .filter((pt) =>
      target.branchId
        ? pt.branchId === target.branchId
        : pt.rawModeIndex === target.rawModeIndex,
    )
    .toSorted((a, b) => a.pathS - b.pathS);
  const idx = branchPts.findIndex(
    (pt) =>
      pt.sampleIndex === target.sampleIndex &&
      pt.rawModeIndex === target.rawModeIndex,
  );
  if (idx < 0 || branchPts.length < 2) return null;
  const left = branchPts[Math.max(0, idx - 1)]!;
  const right = branchPts[Math.min(branchPts.length - 1, idx + 1)]!;
  const dk = right.pathS - left.pathS;
  if (!Number.isFinite(dk) || Math.abs(dk) < 1e-12) return null;
  const dOmega = 2 * Math.PI * (right.frequencyHz - left.frequencyHz);
  return dOmega / dk;
}

export interface AnalyzeSummaryFact {
  readonly label: string;
  readonly value: string;
}

/**
 * Concise summary card (<= 4 facts) + 1-click `"Open in Analyze → <Module>"` CTA
 * replacing cramped 190–220 px mini-charts and fragmented legacy phase controls
 * inside narrow Selection Inspector drawers (Spec §4.4).
 */
export function OpenInAnalyzeSummaryCard({
  description,
  facts,
  focus,
  moduleId,
  moduleLabel,
  selection,
  splitMode,
  viewSurface,
}: {
  readonly description?: string;
  readonly facts: readonly AnalyzeSummaryFact[];
  readonly focus?: AnalysisFocus;
  readonly moduleId: AnalyzeModuleId;
  readonly moduleLabel: string;
  readonly selection: Selection;
  readonly splitMode?: AnalyzeSplitMode;
  readonly viewSurface?: AnalyzeViewSurface;
}) {
  const kernel = useContext(KernelContext);
  const ref = frequencyDomainRef(selection);

  const handleOpen = useCallback(() => {
    if (!kernel) return;
    const existingSource = kernel.analysisContext?.get().activeSource;
    const sessionId = kernel.api?.getActiveSessionId?.() ?? "current";
    const runId = ref?.analysisRunId ?? "current";
    const source: AnalysisSource = existingSource ?? {
      kind: "active-study",
      id: buildActiveStudySourceId({
        apiBaseUrl: kernel.api?.getBaseUrl?.() ?? null,
        sessionId,
        sessionScopeKey: kernel.api?.getSessionScopeKey?.() ?? null,
        runId,
      }),
      sessionId,
      runId,
      stageId: ref?.analysisStageId,
      status: "completed",
      label: selection.label || moduleLabel,
    };
    const mergedFocus: AnalysisFocus | undefined =
      focus ??
      (ref
        ? {
            stageId: ref.analysisStageId,
            datasetId: ref.datasetId,
            branchId: ref.branchId,
            modeId: ref.modeId,
            frequencyHz:
              typeof ref.frequencyHz === "number" ? ref.frequencyHz : undefined,
          }
        : undefined);

    if (kernel.commands.get(OPEN_ANALYZE_FOR_SOURCE_COMMAND_ID)) {
      void kernel.commands.execute(
        OPEN_ANALYZE_FOR_SOURCE_COMMAND_ID,
        createCommandContext("inspector", kernel, {
          input: {
            source,
            moduleId,
            focus: mergedFocus,
            viewSurface,
            splitMode,
          },
          sourceDetail: selection.kind ?? "inspector.analyze-cta",
        }),
      );
      return;
    }

    kernel.analysisContext?.applyOpenTarget({
      source,
      moduleId,
      focus: mergedFocus ?? null,
      viewSurface,
      splitMode,
    });
    kernel.layout.setActiveViewportMainModule("analysis-plots");
    kernel.layout.setFocusedSlot("viewport-main");
  }, [focus, kernel, moduleId, moduleLabel, ref, selection.kind, selection.label, splitMode, viewSurface]);

  const cappedFacts = facts.slice(0, 4);

  return (
    <div
      className="grid gap-2 rounded border border-fm-border bg-fm-surface p-2.5 text-xs"
      data-open-in-analyze-card={moduleId}
    >
      {cappedFacts.length > 0 ? (
        <dl className="m-0 grid grid-cols-2 gap-x-3 gap-y-1.5 tabular-nums">
          {cappedFacts.map((fact) => (
            <div className="min-w-0" key={fact.label}>
              <dt className="text-fm-2xs text-fm-muted">{fact.label}</dt>
              <dd className="m-0 truncate font-medium text-fm-primary">
                {fact.value}
              </dd>
            </div>
          ))}
        </dl>
      ) : null}
      {description ? (
        <p className="m-0 text-fm-xs text-fm-secondary">{description}</p>
      ) : null}
      <div>
        <Button
          disabled={!kernel}
          size="sm"
          type="button"
          variant="primary"
          onClick={handleOpen}
        >
          <ExternalLink aria-hidden="true" size={13} />
          <span>{`Open in Analyze → ${moduleLabel}`}</span>
        </Button>
      </div>
    </div>
  );
}

export function makeSimplePhysicsResultSpec({
  breadcrumbs,
  commitMode = "readOnly",
  extraMenuActions,
  facts,
  hasOverrides,
  id,
  kindLabel,
  notices,
  onResetDisplay,
  primaryHeaderAction,
  rows,
  sectionTitle,
  stateLabel = "Published",
  title,
}: {
  breadcrumbs: readonly string[];
  commitMode?: "readOnly" | "liveViewport";
  extraMenuActions?: InspectorSpec<ReadOnlySpectralResultDraft>["header"]["extraMenuActions"];
  facts: ReadonlyArray<{ id: string; label: string; value: string }>;
  hasOverrides?: (draft: ReadOnlySpectralResultDraft) => boolean;
  id: string;
  kindLabel: string;
  notices?: InspectorSpec<ReadOnlySpectralResultDraft>["notices"];
  onResetDisplay?: () => void;
  primaryHeaderAction?: InspectorSpec<ReadOnlySpectralResultDraft>["header"]["primaryHeaderAction"];
  rows: InspectorSpec<ReadOnlySpectralResultDraft>["sections"][number]["rows"];
  sectionTitle: string;
  stateLabel?: string;
  title: string;
}): InspectorSpec<ReadOnlySpectralResultDraft> {
  return {
    id,
    header: {
      breadcrumbs: breadcrumbs.map((b, idx) => ({ id: `b-${idx}`, label: b })),
      ...(primaryHeaderAction ? { primaryHeaderAction } : {}),
      ...(extraMenuActions ? { extraMenuActions } : {}),
    },
    identity: {
      domain: "physics",
      icon: Waves,
      title: () => title,
      kindLabel,
      statePill: () => ({ tone: "ok", label: stateLabel }),
    },
    facts: () => facts,
    ...(notices ? { notices } : {}),
    sections: [
      {
        id: "primary",
        title: sectionTitle,
        icon: Activity,
        defaultOpen: true,
        live: commitMode === "liveViewport",
        rows,
      },
    ],
    commitBar:
      commitMode === "liveViewport"
        ? {
            mode: "liveViewport",
            hasOverrides: (draft) =>
              hasOverrides ? hasOverrides(draft) : Boolean(onResetDisplay),
            onResetDisplay: () => onResetDisplay?.(),
          }
        : { mode: "readOnly" },
  };
}
