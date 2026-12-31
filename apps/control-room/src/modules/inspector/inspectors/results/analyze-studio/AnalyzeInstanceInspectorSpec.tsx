"use client";

import { SignalRecordingField } from "@/shared/analysis/SignalRecordingField";
import { resetRecordingParams, resolveSignalRecording } from "@/shared/domain/analysis/signalRecording";
import { SignalSettingsFields } from "@/shared/analysis/SignalSettingsFields";
import { isSignalAnalysis, signalSettingsProblem } from "@/shared/domain/analysis/signalSettings";
import {
  Activity,
  BookOpen,
  Code2,
  Database,
  Eye,
  Play,
  RotateCcw,
  SlidersHorizontal,
  Sparkles,
  Square,
  Target,
  Waves,
} from "lucide-react";
import { useCallback, useMemo, type ReactNode } from "react";

import {
  ANALYZE_MODULE_REGISTRY,
  matchCompatibleAnalyticalModels,
  type AnalysisInstance,
  type AnalysisTargetScope,
  type AnalyticalLineStyle,
  type AnalyticalModelCatalogSummary,
  type AnalyzeModuleDefinition,
  type AnalyzeWorkspaceRuntimeState,
  type AnalyzeWorkspaceStore,
} from "@/kernel/analysis";
import type { Selection } from "@/kernel/selection/selectionTypes";
import { copyTextToClipboard } from "@/shared/browser/copyTextToClipboard";
import { defaultWavevectorAngleDeg, effectiveSpaceTimeGridShape } from "@/shared/domain/analysis/stage2SignalPipeline";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";

import {
  InspectorTemplate,
  type InspectorActionContext,
  type InspectorFact,
  type InspectorNotice,
  type InspectorSectionSpec,
  type InspectorSpec,
  type InspectorTone,
} from "../../../template";
import { buildPythonSnippetForInstance, createLinkedReferenceBinding } from "./analyzeStudioInspectorHelpers";

export interface AnalyzeInstanceInspectorExtensions {
  /** Optional Stage 1D Target Scope section provided by shared analysis UI. */
  readonly renderTargetScopeSection?: (props: {
    readonly instance: AnalysisInstance;
    readonly workspace: AnalyzeWorkspaceStore;
  }) => ReactNode;
  /** Optional Stage 1E Analytical Models reference section provided by shared analysis UI. */
  readonly renderAnalyticalModelsSection?: (props: {
    readonly instance: AnalysisInstance;
    readonly definition: AnalyzeModuleDefinition | null;
    readonly workspace: AnalyzeWorkspaceStore;
  }) => ReactNode;
}

export interface AnalyzeInstanceInspectorProps {
  readonly instance: AnalysisInstance;
  readonly state: AnalyzeWorkspaceRuntimeState;
  readonly workspace: AnalyzeWorkspaceStore;
  readonly extensions?: AnalyzeInstanceInspectorExtensions;
  readonly onCompute?: (instance: AnalysisInstance) => Promise<void> | void;
  readonly onCancel?: (instance: AnalysisInstance) => void;
}

interface InstanceInspectorDraft {
  readonly label: string;
  readonly sourceId: string;
  readonly targetKind: AnalysisTargetScope["kind"];
  readonly component: string;
  readonly windowFunction: string;
  readonly zeroPadFactor: string;
  readonly spaceWindow: string;
  readonly kZeroPadFactor: string;
  readonly axisAngleDeg: number;
  readonly baselineMode: string;
  readonly methodId: string;
  readonly yScale: "linear" | "log";
  readonly lineStyle: AnalyticalLineStyle;
  readonly colorToken: string;
}

const EMPTY_ERRORS: ReadonlyMap<string, string> = new Map();
const EMPTY_TOUCHED: ReadonlySet<string> = new Set();

function statusToneForInstance(status: AnalysisInstance["status"]): InspectorTone {
  switch (status) {
    case "ready":
      return "ok";
    case "running":
      return "live";
    case "stale":
      return "stale";
    case "failed":
      return "err";
    case "draft":
      return "neutral";
  }
}

function statusLabelForInstance(status: AnalysisInstance["status"]): string {
  switch (status) {
    case "ready":
      return "Ready";
    case "running":
      return "Running";
    case "stale":
      return "Stale";
    case "failed":
      return "Failed";
    case "draft":
      return "Draft";
  }
}

function draftFromInstance(
  instance: AnalysisInstance,
  definition: AnalyzeModuleDefinition | null,
  inspections: AnalyzeWorkspaceRuntimeState["sourceInspections"],
  sources: AnalyzeWorkspaceRuntimeState["sources"],
): InstanceInspectorDraft {
  const params = instance.draftParams;
  const base = instance.sourceId ? inspections[instance.sourceId] : undefined;
  const inspection = isSignalAnalysis(instance.moduleId)
    ? resolveSignalRecording(sources.find(s => s.id === instance.sourceId), base, params, instance.inputBindings).inspection
    : base;
  const meta = inspection?.trajectoryInspect;
  const gridShape = effectiveSpaceTimeGridShape(
    meta?.grid_shape, instance.targetScope, inspection?.targetCatalog ?? meta?.target_catalog,
  );
  return {
    label: instance.label,
    sourceId: instance.sourceId ?? "__none__",
    targetKind: instance.targetScope.kind,
    component: typeof params.component === "string" ? params.component : "mz",
    windowFunction: typeof params.window === "string" ? params.window : "hann",
    zeroPadFactor: String(params.zeroPadFactor ?? 2),
    spaceWindow: typeof params.spaceWindow === "string" ? params.spaceWindow : "hann",
    kZeroPadFactor: String(params.kZeroPadFactor ?? 2),
    axisAngleDeg: typeof params.axisAngleDeg === "number"
      ? params.axisAngleDeg
      : defaultWavevectorAngleDeg(gridShape),
    baselineMode: typeof params.baseline === "string" ? params.baseline : "mean",
    methodId:
      typeof params.methodId === "string"
        ? params.methodId
        : instance.moduleId === "analysis.space-time-fft" && params.operation === "dispersion_3d"
          ? "dispersion_3d"
          : (definition?.methods[0]?.id ?? "default"),
    yScale: instance.presentation.yScale ?? "linear",
    lineStyle: instance.presentation.lineStyle ?? "solid",
    colorToken: instance.presentation.colorToken ?? "mauve",
  };
}

/**
 * Canonical unified 8-slot `InspectorTemplate` for any `AnalysisInstance` (Spec 36 §2).
 *
 * Conditional sections in canonical order:
 *   `Input` -> `Target` -> `Quantity & Component` -> `Time / Sweep Window` ->
 *   `Method` -> `Analytical Models` -> `View` (live) + CommitBar (`Compute / Revert / Copy Python`).
 *
 * Editing computational parameters mutates ONLY this `instanceId` in `AnalyzeWorkspaceStore`
 * (marking downstream dependents stale via DAG); editing `View` settings NEVER triggers stale.
 */
export function AnalyzeInstanceInspector({
  instance,
  state,
  workspace,
  extensions,
  onCompute,
  onCancel,
}: AnalyzeInstanceInspectorProps) {
  const definition = useMemo(
    () => ANALYZE_MODULE_REGISTRY.getDefinition(instance.moduleId) ?? null,
    [instance.moduleId],
  );

  const draft = useMemo(
    () => draftFromInstance(instance, definition, state.sourceInspections, state.sources),
    [definition, instance, state.sourceInspections, state.sources],
  );

  const baseline = useMemo(() => {
    if (!instance.committedParams) return draft;
    return draftFromInstance(
      {
        ...instance,
        draftParams: instance.committedParams,
        ...(instance.committedSnapshot
          ? {
              sourceId: instance.committedSnapshot.sourceId,
              targetScope: instance.committedSnapshot.targetScope,
            }
          : {}),
      },
      definition,
      state.sourceInspections,
      state.sources,
    );
  }, [definition, draft, instance, state.sourceInspections, state.sources]);

  const dirtyFields = useMemo(() => {
    const dirty = new Set<string>();
    if (!instance.committedParams) return dirty;
    for (const key of Object.keys(draft) as (keyof InstanceInspectorDraft)[]) {
      if (key === "yScale" || key === "lineStyle" || key === "colorToken" || key === "label") {
        continue;
      }
      if (draft[key] !== baseline[key]) {
        dirty.add(key);
      }
    }
    return dirty;
  }, [baseline, draft, instance.committedParams]);

  const selection = useMemo<Selection>(
    () => ({
      kind: "results.postprocessing.definition",
      nodeId: `analyze:instance:${instance.instanceId}`,
      label: instance.label,
      objectId: null,
      ref: null,
      moduleSource: "analysis-plots",
    }),
    [instance.instanceId, instance.label],
  );

  const handleFieldChange = useCallback(
    <K extends keyof InstanceInspectorDraft & string>(
      key: K,
      value: InstanceInspectorDraft[K],
    ) => {
      if (key === "label" && typeof value === "string") {
        workspace.renameInstance(instance.instanceId, value);
        return;
      }
      // Presentation-only View settings NEVER mark compute stale!
      if (key === "yScale" && (value === "linear" || value === "log")) {
        workspace.updateInstancePresentation(instance.instanceId, { yScale: value });
        return;
      }
      if (
        key === "lineStyle" &&
        (value === "solid" || value === "dashed" || value === "dotted")
      ) {
        workspace.updateInstancePresentation(instance.instanceId, { lineStyle: value });
        return;
      }
      if (key === "colorToken" && typeof value === "string") {
        workspace.updateInstancePresentation(instance.instanceId, { colorToken: value });
        return;
      }
      if (key === "sourceId" && typeof value === "string") {
        if (isSignalAnalysis(instance.moduleId)) {
          const sourceId = value === "__none__" ? null : value;
          if (instance.sourceId === sourceId) return;
          workspace.updateInstanceDraft(instance.instanceId, {
            sourceId, sourceRevision: sourceId ? workspace.get().sourceRevisions[sourceId] ?? null : null,
            inputBindings: instance.inputBindings.filter(binding => binding.kind !== "source_dataset"),
            targetScope: { kind: "all_recorded_samples" },
            draftParams: resetRecordingParams(instance.draftParams, null, true),
          });
          return;
        }
        workspace.changeInstanceSource(
          instance.instanceId,
          value === "__none__" ? null : value,
        );
        return;
      }
      if (key === "targetKind" && typeof value === "string") {
        const nextScope: AnalysisTargetScope =
          value === "all_recorded_samples"
            ? { kind: "all_recorded_samples" }
            : value === "entire_magnetic_domain"
              ? { kind: "entire_magnetic_domain" }
              : { kind: "entire_domain" };
        workspace.updateInstanceDraft(instance.instanceId, { targetScope: nextScope });
        return;
      }
      if (key === "component") {
        workspace.patchInstanceDraftParams(instance.instanceId, { component: value });
      } else if (key === "windowFunction") {
        workspace.patchInstanceDraftParams(instance.instanceId, { window: value });
      } else if (key === "zeroPadFactor" || key === "kZeroPadFactor") {
        workspace.patchInstanceDraftParams(instance.instanceId, { [key]: Number(value) });
      } else if (key === "spaceWindow" || key === "axisAngleDeg") {
        workspace.patchInstanceDraftParams(instance.instanceId, { [key]: value });
      } else if (key === "baselineMode") {
        workspace.patchInstanceDraftParams(instance.instanceId, { baseline: value });
      } else if (key === "methodId") {
        workspace.patchInstanceDraftParams(instance.instanceId, {
          methodId: value,
          ...(instance.moduleId === "analysis.space-time-fft" ? { operation: value } : {}),
          ...(instance.moduleId === "analysis.fft-spectrum" ? {
            fftMethod: value === "temporal_fft_incoherent" ? "incoherent_power" : "coherent_mean",
          } : {}),
        });
      }
    },
    [instance, workspace],
  );

  const handleRevertField = useCallback(
    (fieldKey: string) => {
      if (fieldKey === "axisAngleDeg" && typeof instance.committedParams?.axisAngleDeg !== "number") {
        const draftParams = { ...instance.draftParams };
        delete draftParams.axisAngleDeg;
        workspace.updateInstanceDraft(instance.instanceId, { draftParams });
        return;
      }
      if (fieldKey in baseline) {
        const k = fieldKey as keyof InstanceInspectorDraft & string;
        handleFieldChange(k, baseline[k]);
      }
    },
    [baseline, handleFieldChange, instance, workspace],
  );

  const spec = useMemo<InspectorSpec<InstanceInspectorDraft>>(() => {
    const showInputSection = !definition || definition.inputContract !== "none";
    const showTargetSection = Boolean(
      showInputSection &&
        definition?.category !== "analytical-models" &&
        definition?.inputContract !== "multi-input",
    );
    const signal = isSignalAnalysis(instance.moduleId);
    const boundSource = instance.sourceId
      ? state.sources.find((s) => s.id === instance.sourceId) ?? null
      : null;
    const base = instance.sourceId ? state.sourceInspections[instance.sourceId] : undefined;
    const recording = resolveSignalRecording(boundSource, base, instance.draftParams, instance.inputBindings);
    const inspection = signal ? recording.inspection : base;
    const signalProblem = (signal ? recording.problem : null) ?? signalSettingsProblem(instance.moduleId, instance.draftParams, instance.targetScope, inspection);
    const acceptedQuantities = definition?.acceptedReferenceQuantities ?? [];
    const showAnalyticalModelsSection = acceptedQuantities.length > 0;

    const compatibleWorkspaceModels = state.analyticalModels.filter((m) => {
      const summary: AnalyticalModelCatalogSummary = {
        modelId: m.modelId,
        modelVersion: m.modelVersion,
        title: m.label,
        category: m.modelId,
        outputQuantities:
          m.modelId.includes("kalinikos")
            ? ["f_of_k", "f_of_kx_ky", "v_g_of_k"]
            : ["f0_scalar", "f_of_H", "ellipticity_of_H"],
        supportsEvaluate: true,
        supportsFit: true,
        supportsValidate: true,
        supportsParameterSweep: true,
      };
      return matchCompatibleAnalyticalModels(acceptedQuantities, [summary]).length > 0;
    });


    const facts: InspectorFact[] = [
      { id: "module", label: "Module", value: instance.moduleId === "analysis.space-time-fft" &&
          draft.methodId === "dispersion_3d" ? "S(kx, ky, f)" : definition?.shortTitle ?? instance.moduleId },
      ...(boundSource ? [{ id: "source", label: "Source", value: boundSource.label }] : []),
      ...(instance.computeRevision > 0
        ? [{ id: "rev", label: "Result rev", value: `r${instance.resultRevision}` }]
        : []),
      ...(instance.analyticalRefs.length > 0
        ? [{ id: "refs", label: "Models", value: String(instance.analyticalRefs.length) }]
        : []),
    ];

    const notices: InspectorNotice<InstanceInspectorDraft>[] = [];
    if (signalProblem) {
      notices.push({ id: "signal-settings", tone: "err", title: "Check analysis settings", text: signalProblem });
    }
    if (instance.status === "stale" && instance.staleReason) {
      notices.push({
        id: "stale-notice",
        tone: "warn",
        title: "Result is stale",
        text: instance.staleReason,
      });
    }
    if (instance.status === "failed" && instance.lastError) {
      notices.push({
        id: "failed-notice",
        tone: "err",
        title: "Compute failed",
        text: instance.lastError,
      });
    }

    const sourceOptions = [
      { value: "__none__", label: "Unbound draft" },
      ...state.sources.map((src) => ({ value: src.id, label: src.label })),
    ];

    const sections: InspectorSectionSpec<InstanceInspectorDraft>[] = [];

    if (showInputSection) {
      const isMultiInput =
        definition?.inputContract === "multi-input" ||
        instance.moduleId === "analysis.comparison";
      const boundInstanceIds = new Set(
        instance.inputBindings
          .filter((b) => b.kind === "instance_output")
          .map((b) => b.instanceId),
      );
      const candidateInstances = state.instances.filter(
        (cand) =>
          cand.instanceId !== instance.instanceId &&
          !boundInstanceIds.has(cand.instanceId),
      );

      sections.push({
        id: "input",
        title: "Input",
        icon: Database,
        defaultOpen: true,
        summary: () =>
          isMultiInput
            ? `${instance.inputBindings.length} bound`
            : (boundSource?.label ?? "Unbound"),
        rows: isMultiInput
          ? [
              {
                type: "custom",
                render: () => (
                  <div
                    className="flex flex-col gap-2"
                    data-analyze-comparison-inputs="true"
                  >
                    {instance.inputBindings.length === 0 ? (
                      <p className="text-xs text-[var(--fm-text-muted)]">
                        No inputs bound yet. Add computed or draft analyses below to compare
                        them on a common physical axis.
                      </p>
                    ) : (
                      instance.inputBindings.map((binding, idx) => {
                        const label =
                          binding.label ??
                          (binding.kind === "instance_output"
                            ? (state.instances.find(
                                (i) => i.instanceId === binding.instanceId,
                              )?.label ?? binding.instanceId)
                            : binding.kind === "analytical_model"
                              ? (state.analyticalModels.find(
                                  (m) => m.modelInstanceId === binding.modelInstanceId,
                                )?.label ?? binding.modelInstanceId)
                              : binding.role);
                        return (
                          <div
                            className="flex items-center justify-between gap-2 rounded-md border border-[var(--fm-border-subtle)] bg-[var(--fm-bg-panel)] px-2 py-1.5"
                            data-analyze-input-binding-index={String(idx)}
                            key={`${binding.kind}:${binding.role}:${idx}`}
                          >
                            <div className="min-w-0">
                              <div className="truncate text-xs font-medium">{label}</div>
                              <div className="text-xs text-[var(--fm-text-muted)]">
                                {binding.role} · {binding.kind.replaceAll("_", " ")}
                              </div>
                            </div>
                            <Button
                              size="sm"
                              type="button"
                              variant="ghost"
                              onClick={() =>
                                workspace.updateInstanceDraft(instance.instanceId, {
                                  inputBindings: instance.inputBindings.filter(
                                    (_, i) => i !== idx,
                                  ),
                                })
                              }
                            >
                              Remove
                            </Button>
                          </div>
                        );
                      })
                    )}
                    {candidateInstances.length > 0 ? (
                      <div className="flex flex-wrap gap-1.5">
                        {candidateInstances.map((cand) => (
                          <Button
                            data-analyze-bind-instance={cand.instanceId}
                            key={cand.instanceId}
                            size="sm"
                            type="button"
                            variant="secondary"
                            onClick={() =>
                              workspace.updateInstanceDraft(instance.instanceId, {
                                inputBindings: [
                                  ...instance.inputBindings,
                                  {
                                    kind: "instance_output",
                                    role: `series_${instance.inputBindings.length + 1}`,
                                    instanceId: cand.instanceId,
                                    outputId: "spectrum",
                                    outputRevision: String(cand.resultRevision),
                                    label: cand.label,
                                  },
                                ],
                              })
                            }
                          >
                            + {cand.label}
                          </Button>
                        ))}
                      </div>
                    ) : null}
                  </div>
                ),
              },
            ]
          : [
              {
                type: "select",
                key: "sourceId",
                label: "Data source",
                options: sourceOptions,
              },
              ...(signal ? [{
                type: "custom" as const,
                label: "Recording",
                render: () => (
                  <SignalRecordingField workspace={workspace} selection={recording} bindings={instance.inputBindings}
                    onChange={change => workspace.updateInstanceDraft(instance.instanceId, {
                      ...(change.inputBindings ? { inputBindings: change.inputBindings } : {}),
                      draftParams: resetRecordingParams(instance.draftParams, change.arrayName, Boolean(change.inputBindings)),
                      targetScope: { kind: "all_recorded_samples" },
                    })} />
                ),
              }] : []),
              ...(instance.inputBindings.length > 0
                ? [
                    {
                      type: "readonly" as const,
                      label: "Explicit bindings",
                      format: () => String(instance.inputBindings.length),
                    },
                  ]
                : []),
            ],
      });
    }

    if (showTargetSection) {
      sections.push({
        id: "target",
        title: "Target",
        icon: Target,
        defaultOpen: true,
        summary: () => instance.targetScope.kind.replaceAll("_", " "),
        rows: extensions?.renderTargetScopeSection
          ? [
              {
                type: "custom",
                render: () =>
                  extensions.renderTargetScopeSection!({ instance, workspace }),
              },
            ]
          : [
              {
                type: "select",
                key: "targetKind",
                label: "Domain scope",
                options: [
                  { value: "entire_domain", label: "Entire magnetic domain" },
                  { value: "all_recorded_samples", label: "All recorded samples" },
                ],
              },
            ],
      });
    }

    if (signal) {
      sections.push({
        id: "signal-settings",
        title: "Analysis settings",
        icon: SlidersHorizontal,
        defaultOpen: true,
        summary: () => draft.component,
        rows: [{
          type: "custom",
          label: "Signal processing",
          render: () => (
            <SignalSettingsFields moduleId={instance.moduleId} params={instance.draftParams}
              inspection={inspection} target={instance.targetScope}
              onPatch={changes => workspace.patchInstanceDraftParams(instance.instanceId, changes)} />
          ),
        }],
      });
    }
    if (instance.moduleId === "analysis.postprocess") {
      sections.push(
        {
          id: "quantity-component",
          title: "Quantity & Component",
          icon: Activity,
          defaultOpen: true,
          summary: () => draft.component,
          rows: [
            {
              type: "segmented",
              key: "component",
              label: "Component",
              options: [
                { value: "mx", label: "mx" },
                { value: "my", label: "my" },
                { value: "mz", label: "mz" },
                { value: "transverse", label: "m⊥" },
              ],
            },
          ],
        },
        {
          id: "time-window",
          title: "Time / Sweep Window",
          icon: Waves,
          defaultOpen: true,
          summary: () => `${draft.windowFunction} · ×${draft.zeroPadFactor}`,
          rows: [
            {
              type: "select",
              key: "windowFunction",
              label: "Window function",
              options: [
                { value: "hann", label: "Hann" },
                { value: "hamming", label: "Hamming" },
                { value: "blackman_harris", label: "Blackman–Harris" },
                { value: "rect", label: "Rectangular" },
              ],
            },
            {
              type: "select",
              key: "zeroPadFactor",
              label: "Zero-padding factor",
              options: [1, 2, 4, 8]
                .map((factor) => ({ value: String(factor), label: `×${factor}` })),
            },
            {
              type: "select",
              key: "baselineMode",
              label: "Baseline removal",
              options: [
                { value: "mean", label: "Subtract mean" },
                { value: "initial", label: "Subtract t₀" },
                { value: "raw", label: "None (raw)" },
              ],
            },
          ],
        },
      );
    }

    if (!signal && definition && definition.methods.length > 0) {
      sections.push({
        id: "method",
        title: "Method",
        icon: SlidersHorizontal,
        defaultOpen: true,
        summary: () =>
          definition.methods.find((m) => m.id === draft.methodId)?.label ??
          definition.methods[0]!.label,
        rows: [
          {
            type: "select",
            key: "methodId",
            label: "Algorithm",
            options: definition.methods.map((m) => ({
              value: m.id,
              label: m.label,
            })),
          },
        ],
      });
    }

    if (showAnalyticalModelsSection) {
      const primaryModelBindingsCount = instance.inputBindings.filter(
        (b) => b.kind === "analytical_model",
      ).length;
      const refSummary =
        instance.moduleId === "analysis.analytical-study" &&
        primaryModelBindingsCount > 0
          ? `${primaryModelBindingsCount} primary · ${instance.analyticalRefs.length} overlays`
          : `${instance.analyticalRefs.length} attached`;
      sections.push({
        id: "analytical-models",
        title: "Analytical Models",
        icon: BookOpen,
        defaultOpen: instance.analyticalRefs.length > 0,
        summary: () => refSummary,
        rows: extensions?.renderAnalyticalModelsSection
          ? [
              {
                type: "custom",
                render: () =>
                  extensions.renderAnalyticalModelsSection!({
                    instance,
                    definition,
                    workspace,
                  }),
              },
            ]
          : [
              {
                type: "custom",
                render: () => (
                  <div className="flex flex-col gap-2">
                    {instance.analyticalRefs.length === 0 ? (
                      <p className="text-xs text-[var(--fm-text-muted)]">
                        No analytical model references attached. Link an existing model from
                        the tree without modifying this spectrum.
                      </p>
                    ) : (
                      instance.analyticalRefs.map((ref) => (
                        <div
                          className="flex items-center justify-between gap-2 rounded-md border border-[var(--fm-border-subtle)] bg-[var(--fm-bg-panel)] px-2 py-1.5"
                          key={ref.referenceId}
                        >
                          <div className="min-w-0">
                            <div className="truncate text-xs font-medium">{ref.label}</div>
                            <div className="text-xs text-[var(--fm-text-muted)]">
                              {ref.bindingMode} · {ref.quantityKind}
                            </div>
                          </div>
                          <div className="flex items-center gap-1">
                            <Badge variant="secondary">{ref.status}</Badge>
                            <Button
                              size="sm"
                              type="button"
                              variant="ghost"
                              onClick={() =>
                                workspace.detachAnalyticalReference(
                                  instance.instanceId,
                                  ref.referenceId,
                                )
                              }
                            >
                              Detach
                            </Button>
                          </div>
                        </div>
                      ))
                    )}
                    {compatibleWorkspaceModels.length > 0 ? (
                      <div className="flex flex-wrap gap-1.5">
                        {compatibleWorkspaceModels.map((model) => (
                          <Button
                            key={model.modelInstanceId}
                            size="sm"
                            type="button"
                            variant="secondary"
                            onClick={() =>
                              workspace.attachAnalyticalReference(
                                instance.instanceId,
                                createLinkedReferenceBinding(
                                  model,
                                  acceptedQuantities[0] ?? "f0_scalar",
                                ),
                              )
                            }
                          >
                            Link {model.label}
                          </Button>
                        ))}
                      </div>
                    ) : null}
                  </div>
                ),
              },
            ],
      });
    }

    sections.push({
      id: "view-presentation",
      title: "View",
      icon: Eye,
      live: true,
      defaultOpen: false,
      summary: () => `${draft.yScale} · ${draft.lineStyle}`,
      rows: [
        {
          type: "segmented",
          key: "yScale",
          label: "Y-axis scale",
          options: [
            { value: "linear", label: "Linear" },
            { value: "log", label: "Log" },
          ],
        },
        {
          type: "segmented",
          key: "lineStyle",
          label: "Line style",
          options: [
            { value: "solid", label: "Solid" },
            { value: "dashed", label: "Dashed" },
            { value: "dotted", label: "Dotted" },
          ],
        },
      ],
    });

    const isRunning = instance.status === "running";
    const canRevert =
      instance.status === "stale" ||
      dirtyFields.size > 0 ||
      instance.committedParams !== null;
    const missingSourceReason =
      showInputSection &&
      definition?.inputContract === "single-source" &&
      !instance.sourceId
        ? "Select a data source in Input before Compute."
        : null;

    return {
      id: `analyze-instance-${instance.moduleId}`,
      header: {
        breadcrumbs: [
          { id: "analyze-root", label: "Analyze" },
          { id: "analyses-root", label: "Analyses" },
          { id: instance.instanceId, label: instance.label },
        ],
        searchable: true,
      },
      identity: {
        domain: "study",
        icon: definition?.icon ?? Sparkles,
        title: (d) => d.label,
        renameFieldKey: "label",
        kindLabel: definition?.title ?? "Analysis Instance",
        entityId: instance.instanceId,
        statePill: () => ({
          tone: statusToneForInstance(instance.status),
          label: statusLabelForInstance(instance.status),
        }),
      },
      facts: () => facts,
      notices: () => notices,
      sections,
      toPythonModuleSnippet: () => buildPythonSnippetForInstance(instance),
      commitBar: {
        mode: "immediate",
        statusMessage: () =>
          isRunning
            ? "Computation running for current attempt."
            : instance.status === "stale"
              ? "Parameters changed since last Compute."
              : instance.status === "ready"
                ? `Result revision r${instance.resultRevision} is up to date.`
                : "Draft configuration — press Compute to execute.",
        actions: [
          ...(isRunning
            ? [
                {
                  id: "cancel-compute",
                  label: "Cancel",
                  icon: Square,
                  variant: "destructive" as const,
                  onRun: async () => {
                    workspace.cancelInstanceCompute(
                      instance.instanceId,
                      instance.activeAttempt?.attemptId,
                    );
                    onCancel?.(instance);
                  },
                },
              ]
            : [
                {
                  id: "compute-instance",
                  label: "Compute",
                  icon: Play,
                  variant: "primary" as const,
                  disabledReason: () => missingSourceReason ?? signalProblem,
                  onRun: async (ctx: InspectorActionContext<InstanceInspectorDraft>) => {
                    if (onCompute) {
                      await onCompute(instance);
                    } else {
                      ctx.notify(
                        "Ready for Compute",
                        `Queued explicit Compute for "${instance.label}".`,
                      );
                    }
                  },
                },
              ]),
          {
            id: "revert-instance",
            label: "Revert",
            icon: RotateCcw,
            variant: "secondary",
            disabledReason: () =>
              canRevert ? null : "No committed configuration to revert to.",
            onRun: async () => {
              workspace.revertInstance(instance.instanceId);
            },
          },
          {
            id: "copy-python",
            label: "Copy Python",
            icon: Code2,
            variant: "outline",
            onRun: async (ctx: InspectorActionContext<InstanceInspectorDraft>) => {
              try {
                await copyTextToClipboard(buildPythonSnippetForInstance(instance));
                ctx.notify("Copied Python configuration", instance.label);
              } catch {
                ctx.notify("Could not copy Python configuration", instance.label, { variant: "error" });
              }
            },
          },
        ],
      },
    };
  }, [
    definition,
    dirtyFields.size,
    draft.component,
    draft.lineStyle,
    draft.methodId,
    draft.windowFunction,
    draft.yScale,
    draft.zeroPadFactor,
    extensions,
    instance,
    onCancel,
    onCompute,
    state.analyticalModels,
    state.instances,
    state.sourceInspections,
    state.sources,
    workspace,
  ]);

  return (
    <InspectorTemplate
      baseline={baseline}
      dirtyFields={dirtyFields}
      draft={draft}
      invalidFields={EMPTY_ERRORS}
      selection={selection}
      spec={spec}
      touchedFields={EMPTY_TOUCHED}
      onFieldChange={handleFieldChange}
      onFieldTouch={() => undefined}
      onRevertField={handleRevertField}
    />
  );
}
