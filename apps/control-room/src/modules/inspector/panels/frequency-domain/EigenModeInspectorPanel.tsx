"use client";

import { ExternalLink, Pin } from "lucide-react";

import {
  buildActiveStudySourceId,
  OPEN_ANALYZE_FOR_SOURCE_COMMAND_ID,
  type ActiveResultFieldRef,
} from "@/kernel/analysis";
import { PIN_MODE_VISUALIZATION_COMMAND } from "@/kernel/analysis-modules/postprocessingCommandContributions";
import { createCommandContext } from "@/kernel/commands/commandContext";
import { useKernel } from "@/kernel/KernelContext";
import {
  useFrequencyDomainEigenModeFieldMetaResource,
  useFrequencyDomainEigenModeResource,
  useFrequencyDomainEigenSpectrumResource,
  useFrequencyDomainManifestResource,
} from "@/kernel/resources/studyRuntimeResources";
import {
  buildEigenSpectrumChartModel,
  eigenModeFieldAvailable,
  frequencyDomainManifestPayload,
  readBdmmSpectrumModeMetadata,
} from "@/shared/domain/analysis/frequencyDomainChartModels";
import {
  buildEigenResidualSummary,
  readEigenModeResourcePayload,
  type EigenResidualSummary,
} from "@/shared/domain/analysis/eigenResidualSummary";
import { formatFrequencyHz } from "@/shared/domain/analysis/frequencyUnits";
import { readFemBdmmMode } from "@/shared/domain/analysis/femBdmm";
import {
  finiteModalScalar,
  modalDampingObservables,
  resolveModalPhasorConvention,
  type ModalDampingObservables,
} from "@/shared/domain/analysis/modalDampingObservables";
import { modalSpectrumMatchesSelection } from "@/shared/domain/analysis/modalResultNodeIdentity";
import { Button } from "@/shared/ui/Button";

import type { InspectorPanelProps } from "../../inspectorTypes";
import { FieldRow } from "../../primitives/FieldRow";
import { InspectorGroup } from "../../primitives/InspectorGroup";
import {
  canPlotSelectedFieldIn3D,
  selectedField3DPlotStatus,
} from "./FrequencyDomainHelpers";
import { buildEigenModeIdentityViewModel } from "./EigenModeInspectorPanel.model";

export function EigenModeInspectorPanel({
  selection,
}: InspectorPanelProps) {
  const summary = useEigenModeSummary(selection);

  return (
    <div
      data-inspector-owner="frequency-domain.eigen-mode"
      data-inspector-surface="eigen-mode"
    >
      <InspectorGroup title={summary.modeIdentity} summary={summary.frequencyDisplay}>
        <FieldRow label="Mode field" value={summary.fieldStatus} />
        <EigenModeAnalyzeActions selection={selection} summary={summary} />
      </InspectorGroup>
      <InspectorGroup collapsible defaultOpen={false} title="Mode details">
        {summary.bdmm ? <>
          <FieldRow label="Sample mode index" value={summary.bdmm.modeIndex?.toString() ?? "not available"} />
          <FieldRow label="Tracked band" value={summary.bdmm.bandIndex?.toString() ?? "not available"} />
          <FieldRow label="Projected relative residual" value={formatNumberOrUnavailable(summary.bdmm.projectedResidual)} />
        </> : null}
        {summary.femBdmm ? <>
          <FieldRow label="Bloch orders" value={String(summary.femBdmm.harmonics.length)} />
          {summary.femBdmm.harmonics.find((h) => h.orders.every((n) => n === 0)) ? (
            <FieldRow label="Zero-order x/y/z weight" value={
              summary.femBdmm.harmonics.find((h) => h.orders.every((n) => n === 0))!.weights
                .map((n) => formatNumber(n)).join(" / ")
            } />
          ) : null}
        </> : null}
        <FieldRow label="Imaginary frequency" value={summary.imaginaryFrequency} />
        <EigenModeDampingFields damping={summary.damping} />
        <FieldRow label="Angular frequency" value={summary.angularFrequency} />
        <EigenModeResidualFields residual={summary.residual} />
        <FieldRow label="Tangent leakage max" value={summary.tangentLeakageMax} />
        <FieldRow label="Dominant polarization" value={summary.dominantPolarization} />
        <FieldRow label="Phase convention" value={summary.phaseConvention} />
        <FieldRow label="Field ID" value={summary.fieldIdLabel} />
        <FieldRow label="Field resource" value={summary.fieldResource} />
      </InspectorGroup>
    </div>
  );
}

EigenModeInspectorPanel.displayName = "EigenModeInspectorPanel";

export function EigenModeResidualFields({
  residual,
}: {
  residual: EigenResidualSummary;
}) {
  return (
    <>
      <FieldRow
        label="Absolute residual (L2)"
        value={formatNumberOrUnavailable(residual.absoluteL2)}
      />
      <FieldRow
        label="Relative residual (L2)"
        value={formatNumberOrUnavailable(residual.relativeL2)}
      />
      <FieldRow label="Residual scope" value={residual.scope} />
      <FieldRow
        label="Spectrum residual (type unspecified)"
        value={formatNumberOrUnavailable(residual.reportedSpectrumResidual)}
      />
    </>
  );
}

export function EigenModeDampingFields({
  damping,
}: {
  damping: ModalDampingObservables;
}) {
  return (
    <>
      <FieldRow
        label="Decay rate Γ / 2π (Hz)"
        value={
          damping.decayRateHz == null
            ? "not available"
            : formatFrequency(damping.decayRateHz)
        }
      />
      <FieldRow
        label="Stability"
        value={damping.stability}
        status={damping.stability}
      />
      <FieldRow
        label="Lifetime"
        value={
          damping.lifetimeSeconds == null
            ? "not available"
            : formatNumber(damping.lifetimeSeconds) + " s"
        }
      />
      <FieldRow
        label="Linewidth (FWHM)"
        value={
          damping.linewidthFwhmHz == null
            ? "not available"
            : formatFrequency(damping.linewidthFwhmHz)
        }
      />
      <FieldRow
        label="Q-factor"
        value={
          damping.qualityFactor == null
            ? "not available"
            : formatNumber(damping.qualityFactor)
        }
      />
    </>
  );
}

function EigenModeAnalyzeActions({
  selection,
  summary,
}: {
  selection: InspectorPanelProps["selection"];
  summary: ReturnType<typeof useEigenModeSummary>;
}) {
  const kernel = useKernel();
  const ref = selection.ref?.type === "frequency-domain" ? selection.ref : null;

  const openInAnalyzeEigensolve = (): void => {
    const sessionId = kernel.api?.getActiveSessionId?.() ?? "current";
    const runId = ref?.analysisRunId ?? "current";
    const source = kernel.analysisContext?.get().activeSource ?? {
      kind: "active-study" as const,
      id: buildActiveStudySourceId({
        apiBaseUrl: kernel.api?.getBaseUrl?.() ?? null,
        sessionId,
        sessionScopeKey: kernel.api?.getSessionScopeKey?.() ?? null,
        runId,
      }),
      sessionId,
      runId,
      stageId: ref?.analysisStageId,
      status: "completed" as const,
      label: summary.modeIdentity,
    };

    if (summary.fieldId && kernel.analysisContext) {
      const nextRef: ActiveResultFieldRef = {
        id: `eigen-mode:${summary.fieldId}`,
        sourceId: source.id,
        sourceKind: "eigen-mode",
        discretization:
          "discretization" in source && source.discretization === "fem"
            ? "fem"
            : "fdm",
        label: summary.modeIdentity,
        runId: ref?.analysisRunId,
        stageId: ref?.analysisStageId,
        fieldId: summary.fieldId,
        sampleIndex: ref?.sampleIndex ?? undefined,
        modeIndex: ref?.modeIndex ?? undefined,
        modeId: ref?.modeId ?? undefined,
        frequencyHz: summary.frequencyHz ?? undefined,
        representation: "phasor",
        showNodes: true,
        showArrows: false,
        plane: "xy",
        sliceFraction: 0.5,
      };
      kernel.analysisContext.setActiveResultFieldRef(nextRef);
    }

    if (kernel.commands.get(OPEN_ANALYZE_FOR_SOURCE_COMMAND_ID)) {
      void kernel.commands.execute(
        OPEN_ANALYZE_FOR_SOURCE_COMMAND_ID,
        createCommandContext("inspector", kernel, {
          input: {
            source,
            moduleId: "analysis.eigensolve",
            focus: {
              stageId: ref?.analysisStageId,
              modeId: ref?.modeId,
              frequencyHz: summary.frequencyHz ?? undefined,
            },
            splitMode: summary.bdmm ? "solo" : "split-3d",
          },
          sourceDetail: "results.eigen.mode",
        }),
      );
      return;
    }

    kernel.layout.setActiveViewportMainModule("analysis-plots");
    kernel.layout.setFocusedSlot("viewport-main");
  };

  return (
    <div
      role="group"
      aria-label="Selected eigen mode Analyze Studio controls"
      className="fm-frequency-domain-visualization-actions"
    >
      <Button
        aria-label="Open selected eigenmode in Analyze Studio"
        className="fm-inspector-action-button"
        size="sm"
        type="button"
        variant="primary"
        onClick={openInAnalyzeEigensolve}
      >
        <ExternalLink aria-hidden="true" size={13} />
        <span>Open in Analyze → Eigensolve</span>
      </Button>
      <Button
        aria-label="Pin Mode Visualization"
        className="fm-inspector-action-button"
        disabled={!summary.fieldId}
        disabledReason="Mode field payload is required to pin a mode visualization"
        size="sm"
        type="button"
        variant="secondary"
        onClick={() => {
          void kernel.commands.execute(
            PIN_MODE_VISUALIZATION_COMMAND,
            createCommandContext("inspector", kernel, {
              sourceDetail: "results.eigen.mode",
            }),
          );
        }}
      >
        <Pin aria-hidden="true" size={13} />
        <span>Pin Mode Visualization</span>
      </Button>
    </div>
  );
}

function useEigenModeSummary(selection: InspectorPanelProps["selection"]) {
  const ref = selection.ref?.type === "frequency-domain" ? selection.ref : null;
  const sampleIndex = ref?.sampleIndex ?? null;
  const modeIndex = ref?.modeIndex ?? null;
  const spectrum = useFrequencyDomainEigenSpectrumResource();
  const isBdmm = record(spectrum.data?.payload)?.solver_model === "fdm_bdmm";
  const eigenMode = useFrequencyDomainEigenModeResource(sampleIndex, modeIndex, { enabled: !isBdmm });
  const fieldMeta = useFrequencyDomainEigenModeFieldMetaResource(
    sampleIndex,
    modeIndex,
    { enabled: !isBdmm },
  );
  const modePublication =
    eigenMode.status === "ready" && eigenMode.data?.status === "ready"
      ? eigenMode.data
      : null;
  const spectrumPublication =
    spectrum.status === "ready" && spectrum.data?.status === "ready"
      ? spectrum.data
      : null;
  const bdmm = modalSpectrumMatchesSelection(spectrumPublication, ref)
    ? readBdmmSpectrumModeMetadata(spectrumPublication?.payload, sampleIndex, modeIndex) : null;
  const femBdmm = modalSpectrumMatchesSelection(spectrumPublication, ref)
    ? readFemBdmmMode(spectrumPublication?.payload, sampleIndex, modeIndex) : null;
  const publication = modePublication ?? spectrumPublication;
  const publicationMatches = modalSpectrumMatchesSelection(publication, ref);
  const spectrumModel = buildEigenSpectrumChartModel(
    modalSpectrumMatchesSelection(spectrumPublication, ref)
      ? spectrumPublication
      : null,
  );
  const spectrumPoint = spectrumModel.points.find(
    (point) =>
      point.sampleIndex === sampleIndex && point.rawModeIndex === modeIndex,
  );
  const modePayload = modalSpectrumMatchesSelection(modePublication, ref)
    ? readEigenModeResourcePayload(modePublication, sampleIndex, modeIndex)
    : null;
  const frequencyHz =
    finiteNumber(modePayload?.frequency_real_hz) ??
    spectrumPoint?.frequencyHz ??
    null;
  const imaginaryFrequencyHz =
    finiteNumber(modePayload?.frequency_imag_hz) ??
    spectrumPoint?.imaginaryFrequencyHz ??
    null;
  const angularFrequency = finiteNumber(
    modePayload?.angular_frequency_rad_per_s,
  );
  const residual = buildEigenResidualSummary(
    modePayload,
    spectrumPoint?.residualNorm,
    spectrumPoint?.residualRelativeL2,
  );
  const tangentLeakage =
    finiteNumber(modePayload?.tangent_leakage_max_abs) ??
    spectrumPoint?.tangentLeakageMax ??
    null;
  const spectrumFieldAvailable =
    !isBdmm && (spectrumPoint == null || eigenModeFieldAvailable(spectrumPoint));
  const fieldId = spectrumFieldAvailable
    ? (ref?.fieldId ??
      fieldMeta.data?.field_id ??
      spectrumPoint?.modeFieldId ??
      null)
    : null;
  const fieldResource = spectrumFieldAvailable
    ? (ref?.resourceRef ??
      fieldMeta.data?.resource_key ??
      spectrumPoint?.modeFieldResourceKey ??
      null)
    : null;
  const identity = buildEigenModeIdentityViewModel({
    branchId: ref?.branchId,
    fieldId,
    modeIndex,
    resourceRef: fieldResource,
    sampleIndex,
  });
  const dominantPolarization = stringValue(modePayload?.dominant_polarization);
  const fieldMetaRecord = record(fieldMeta.data);
  const phaseConvention =
    stringValue(record(fieldMetaRecord?.field_units)?.phase_convention) ??
    stringValue(record(modePayload?.metadata)?.phase_convention) ??
    bdmm?.phaseConvention ??
    "not available";

  const manifest = useFrequencyDomainManifestResource();
  const manifestPayload = record(frequencyDomainManifestPayload(manifest.data));
  const physics = record(manifestPayload?.physics);
  const rawPhasorConvention = resolveModalPhasorConvention(modePayload, physics);
  const damping = modalDampingObservables(
    frequencyHz,
    imaginaryFrequencyHz,
    rawPhasorConvention,
  );
  const generationId = publication?.generation_id ?? null;
  const field3DReady =
    !isBdmm && publicationMatches &&
    fieldMeta.status === "ready" &&
    (!generationId || fieldMeta.data?.generation_id === generationId) &&
    canPlotSelectedFieldIn3D(fieldMeta.data);

  return {
    bdmm,
    femBdmm,
    angularFrequency:
      angularFrequency == null
        ? "not available"
        : `${formatNumber(angularFrequency)} rad/s`,
    damping,
    dominantPolarization: dominantPolarization ?? "not available",
    field3DReady,
    fieldId,
    fieldIdLabel: fieldId ?? "not available",
    fieldResource: fieldResource ?? "not available",
    fieldStatus: bdmm ? "Spatial profiles are available in Python" : !publicationMatches
      ? "Mode field unavailable for this run and stage"
      : fieldId
        ? `${fieldId}; ${
            fieldMeta.status === "ready"
              ? selectedField3DPlotStatus(fieldMeta.data)
              : "metadata unavailable"
          }`
        : "mode field missing",
    frequencyDisplay: formatFrequency(frequencyHz),
    frequencyHz,
    imaginaryFrequency: formatFrequency(imaginaryFrequencyHz),
    modeIdentity: identity.label,
    phaseConvention,
    residual,
    tangentLeakageMax: formatNumberOrUnavailable(tangentLeakage),
  };
}

function record(value: unknown): Record<string, unknown> | null {
  return value && typeof value === "object" && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : null;
}

function finiteNumber(value: unknown): number | null {
  return finiteModalScalar(value);
}

function stringValue(value: unknown): string | null {
  return typeof value === "string" && value.length > 0 ? value : null;
}

function formatNumber(value: number): string {
  return Number.isInteger(value) ? String(value) : value.toPrecision(4);
}

function formatNumberOrUnavailable(value: number | null | undefined): string {
  return value == null || !Number.isFinite(value)
    ? "not available"
    : formatNumber(value);
}

function formatFrequency(valueHz: number | null | undefined): string {
  return formatFrequencyHz(valueHz);
}
