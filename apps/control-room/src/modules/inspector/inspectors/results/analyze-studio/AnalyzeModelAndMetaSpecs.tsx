"use client";

import {
  BookOpen,
  Code2,
  Eye,
  Folder,
  Link2,
  Play,
  RotateCcw,
  SlidersHorizontal,
  Sparkles,
} from "lucide-react";
import { useCallback, useMemo } from "react";

import type {
  AnalysisFolderNode,
  AnalysisInstance,
  AnalyticalExecutionMode,
  AnalyticalLineStyle,
  AnalyticalModelInstance,
  AnalyticalReferenceBinding,
  AnalyzeWorkspaceStore,
  SolverResultStageNode,
} from "@/kernel/analysis";
import type { Selection } from "@/kernel/selection/selectionTypes";
import {
  assessSavedAnalyticalModelRecord,
  formatRecordCompatibilityStatusLabel,
  generateAnalyticalStudyPythonScript,
  inferQuantityForSavedModel,
  type AnalyticalModelManifestDto,
} from "@/shared/domain/analysis/analyticalStudyModel";
import { NumericDraftInput } from "@/shared/ui/NumericDraftInput";
import { Switch } from "@/shared/ui/Switch";

import {
  InspectorTemplate,
  type InspectorSectionSpec,
  type InspectorSpec,
  type InspectorTone,
} from "../../../template";
import {
  buildEvaluateRequestForModel,
  resolveEffectiveModelParametersSi,
  resolveEvaluateQuantityForModel,
} from "./analyzeStudioInspectorHelpers";

const EMPTY_SET: ReadonlySet<string> = new Set();
const EMPTY_ERRORS: ReadonlyMap<string, string> = new Map();

function modelStatusTone(status: AnalyticalModelInstance["status"]): InspectorTone {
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

function modelStatusLabel(status: AnalyticalModelInstance["status"]): string {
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

interface ModelInspectorDraft {
  readonly label: string;
  readonly formulationId: string;
  readonly quantity: string;
  readonly executionMode: AnalyticalExecutionMode;
  readonly visible: boolean;
  readonly lineStyle: AnalyticalLineStyle;
}

export function AnalyzeAnalyticalModelInspector({
  model,
  manifest = null,
  catalogManifests = [],
  workspace,
  onEvaluate,
}: {
  readonly model: AnalyticalModelInstance;
  readonly manifest?: AnalyticalModelManifestDto | null;
  readonly catalogManifests?: readonly AnalyticalModelManifestDto[];
  readonly workspace: AnalyzeWorkspaceStore;
  readonly onEvaluate?: (model: AnalyticalModelInstance) => Promise<void> | void;
}) {
  const effectiveParamsSi = useMemo(
    () => resolveEffectiveModelParametersSi(model, manifest),
    [manifest, model],
  );

  const compatibilityReport = useMemo(() => {
    if (model.recordCompatibility?.status === "blocked_read_only") {
      return model.recordCompatibility;
    }
    const manifestsForCheck =
      catalogManifests.length > 0 ? catalogManifests : manifest ? [manifest] : [];
    return assessSavedAnalyticalModelRecord(
      {
        modelId: model.modelId,
        modelVersion: model.modelVersion,
        contractVersion: model.contractVersion,
        formulationId: model.formulationId,
        enabledEffects: model.enabledEffects,
        parametersSi: model.draftParams,
        quantity: inferQuantityForSavedModel(model),
      },
      manifestsForCheck,
    );
  }, [catalogManifests, manifest, model]);

  const migration = compatibilityReport.status === "proven_migration" ? compatibilityReport : null;
  const isBlockedReadOnly = compatibilityReport.status !== "compatible";
  // A transient composition error in an editable draft must be repairable.
  const lockConfiguration = isBlockedReadOnly &&
    (model.recordCompatibility?.status === "blocked_read_only" ||
      compatibilityReport.code !== "invalid_saved_configuration");

  const draft = useMemo<ModelInspectorDraft>(
    () => ({
      label: model.label,
      formulationId: model.formulationId,
      quantity: resolveEvaluateQuantityForModel(model, manifest),
      executionMode: model.executionMode,
      visible: model.presentation.visible,
      lineStyle: model.presentation.lineStyle ?? "dashed",
    }),
    [manifest, model],
  );

  const selection = useMemo<Selection>(
    () => ({
      kind: "results.postprocessing.definition",
      nodeId: `analyze:model:${model.modelInstanceId}`,
      label: model.label,
      objectId: null,
      ref: null,
      moduleSource: "analysis-plots",
    }),
    [model.label, model.modelInstanceId],
  );

  const handleFieldChange = useCallback(
    <K extends keyof ModelInspectorDraft & string>(
      key: K,
      value: ModelInspectorDraft[K],
    ) => {
      if (key === "label" && typeof value === "string") {
        workspace.renameAnalyticalModelInstance(model.modelInstanceId, value);
      } else if (key === "formulationId" && typeof value === "string") {
        workspace.updateAnalyticalModelDraft(model.modelInstanceId, {
          formulationId: value,
        });
      } else if (key === "quantity" && typeof value === "string") {
        workspace.updateAnalyticalModelDraft(model.modelInstanceId, {
          samplingSpec: { ...model.samplingSpec, quantity: value },
        });
      } else if (
        key === "executionMode" &&
        (value === "evaluate" || value === "fit" || value === "validate")
      ) {
        workspace.updateAnalyticalModelDraft(model.modelInstanceId, {
          executionMode: value,
        });
      } else if (key === "visible" && typeof value === "boolean") {
        workspace.updateAnalyticalModelPresentation(model.modelInstanceId, {
          visible: value,
        });
      } else if (
        key === "lineStyle" &&
        (value === "solid" || value === "dashed" || value === "dotted")
      ) {
        workspace.updateAnalyticalModelPresentation(model.modelInstanceId, {
          lineStyle: value,
        });
      }
    },
    [model.modelInstanceId, model.samplingSpec, workspace],
  );

  const spec = useMemo<InspectorSpec<ModelInspectorDraft>>(() => {
    const enabledEffectsSet = new Set(model.enabledEffects);
    const configurationLockReason = () =>
      lockConfiguration ? compatibilityReport.reason ?? "Configuration is read-only." : null;
    const manifestFormulations = manifest?.formulations ?? [];
    const manifestOutputs = manifest?.outputs ?? [];
    const manifestExtensions = manifest?.extensions ?? [];
    const visibleParameters = manifest
      ? (manifest.parameters ?? []).filter(
          (param) =>
            !param.visible_when_effects ||
            param.visible_when_effects.length === 0 ||
            param.visible_when_effects.some((eff) => enabledEffectsSet.has(eff)),
        )
      : [];
    const fallbackParamKeys =
      visibleParameters.length === 0 ? Object.keys(effectiveParamsSi) : [];

    const sections: InspectorSectionSpec<ModelInspectorDraft>[] = [
      {
        id: "model-config",
        title: "Formulation & Mode",
        icon: SlidersHorizontal,
        defaultOpen: true,
        rows: [
          manifestFormulations.length > 0
            ? {
                type: "select",
                key: "formulationId",
                disabledReason: configurationLockReason,
                label: "Formulation",
                options: manifestFormulations.map((f) => ({
                  value: f.id,
                  label: f.label,
                })),
              }
            : {
                type: "text",
                key: "formulationId",
                disabledReason: configurationLockReason,
                label: "Formulation",
                mono: true,
              },
          ...(manifestOutputs.length > 0
            ? [
                {
                  type: "select" as const,
                  key: "quantity" as const,
                  disabledReason: configurationLockReason,
                  label: "Output quantity",
                  options: manifestOutputs.map((o) => ({
                    value: o.kind,
                    label: o.label,
                  })),
                },
              ]
            : []),
          {
            type: "segmented",
            key: "executionMode",
            disabledReason: configurationLockReason,
            label: "Execution mode",
            options: [
              { value: "evaluate", label: "Evaluate" },
              { value: "fit", label: "Fit" },
              { value: "validate", label: "Validate" },
            ],
          },
        ],
      },
      {
        id: "model-parameters",
        title: "Parameters (SI)",
        icon: Sparkles,
        defaultOpen: true,
        summary: () =>
          `${visibleParameters.length || fallbackParamKeys.length} SI params`,
        rows: [
          {
            type: "custom",
            render: () => (
              <div
                className="flex flex-col gap-2"
                data-analyze-model-params={model.modelInstanceId}
              >
                {visibleParameters.length > 0 ? (
                  visibleParameters.map((param) => {
                    const currentVal =
                      effectiveParamsSi[param.id] ?? param.default_value_si;
                    return (
                      <div
                        className="flex items-center justify-between gap-2"
                        key={param.id}
                      >
                        <div className="min-w-0 flex-1">
                          <div className="truncate text-xs font-medium">
                            {param.label}
                          </div>
                          <div className="font-mono text-xs text-[var(--fm-text-muted)]">
                            {param.symbol} ({param.si_unit})
                          </div>
                        </div>
                        <div className="w-28 shrink-0">
                          <NumericDraftInput
                            aria-label={`${param.label} (${param.si_unit})`}
                            data-analyze-model-param={param.id}
                            disabled={lockConfiguration}
                            max={param.max_si ?? undefined}
                            min={param.min_si ?? undefined}
                            value={currentVal}
                            onCommit={(nextVal) => {
                              if (nextVal === null) return;
                              workspace.updateAnalyticalModelDraft(
                                model.modelInstanceId,
                                {
                                  draftParams: {
                                    ...effectiveParamsSi,
                                    [param.id]: nextVal,
                                  },
                                },
                              );
                            }}
                          />
                        </div>
                      </div>
                    );
                  })
                ) : fallbackParamKeys.length > 0 ? (
                  fallbackParamKeys.map((paramKey) => (
                    <div
                      className="flex items-center justify-between gap-2"
                      key={paramKey}
                    >
                      <span className="truncate font-mono text-xs">{paramKey}</span>
                      <div className="w-28 shrink-0">
                        <NumericDraftInput
                          aria-label={paramKey}
                          data-analyze-model-param={paramKey}
                          value={effectiveParamsSi[paramKey]}
                          disabled={lockConfiguration}
                          onCommit={(nextVal) => {
                            if (nextVal === null) return;
                            workspace.updateAnalyticalModelDraft(
                              model.modelInstanceId,
                              {
                                draftParams: {
                                  ...effectiveParamsSi,
                                  [paramKey]: nextVal,
                                },
                              },
                            );
                          }}
                        />
                      </div>
                    </div>
                  ))
                ) : (
                  <p className="text-xs text-[var(--fm-text-muted)]">
                    Loading SI parameter schema from analytical model library…
                  </p>
                )}
              </div>
            ),
          },
        ],
      },
    ];

    if (manifestExtensions.length > 0) {
      sections.push({
        id: "model-extensions",
        title: "Physical Effects",
        icon: BookOpen,
        defaultOpen: false,
        summary: () => `${model.enabledEffects.length} active`,
        rows: [
          {
            type: "custom",
            render: () => (
              <div className="flex flex-col gap-2">
                {manifestExtensions.map((ext) => {
                  const checked = enabledEffectsSet.has(ext.id);
                  return (
                    <div
                      className="flex items-center justify-between gap-2"
                      key={ext.id}
                    >
                      <div className="min-w-0">
                        <div className="truncate text-xs font-medium">
                          {ext.label}
                        </div>
                        <div className="text-xs text-[var(--fm-text-muted)]">
                          {ext.description}
                        </div>
                      </div>
                      <Switch
                        aria-label={ext.label}
                        checked={checked}
                        disabled={lockConfiguration}
                        onCheckedChange={(nextChecked) => {
                          const nextEffects = nextChecked
                            ? Array.from(new Set([...model.enabledEffects, ext.id]))
                            : model.enabledEffects.filter((id) => id !== ext.id);
                          workspace.updateAnalyticalModelDraft(
                            model.modelInstanceId,
                            { enabledEffects: nextEffects },
                          );
                        }}
                      />
                    </div>
                  );
                })}
              </div>
            ),
          },
        ],
      });
    }

    sections.push({
      id: "model-presentation",
      title: "View",
      icon: Eye,
      live: true,
      defaultOpen: false,
      rows: [
        {
          type: "switch",
          key: "visible",
          label: "Visible in linked plots",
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

    const notices = [
      ...(isBlockedReadOnly && !migration && compatibilityReport?.reason
        ? [
            {
              id: "model-record-compatibility-blocked",
              tone: "err" as const,
              title: "Saved record blocked (read-only)",
              text: compatibilityReport.reason,
            },
          ]
        : []),
      ...(compatibilityReport?.status === "proven_migration" && compatibilityReport.reason
        ? [
            {
              id: "model-record-compatibility-migrated",
              tone: "info" as const,
              title: "Create a migrated copy to evaluate this model",
              text: compatibilityReport.reason,
            },
          ]
        : []),
      ...(model.status === "stale" && model.staleReason
        ? [
            {
              id: "model-stale",
              tone: "warn" as const,
              title: "Model evaluation is stale",
              text: model.staleReason,
            },
          ]
        : []),
      ...(model.status === "failed" && model.lastError
        ? [
            {
              id: "model-failed",
              tone: "err" as const,
              title: "Evaluation failed",
              text: model.lastError,
            },
          ]
        : []),
    ];

    return {
      id: "analyze-analytical-model-inspector",
      header: {
        breadcrumbs: [
          { id: "analyze-root", label: "Analyze" },
          { id: "models-root", label: "Analytical Models" },
          { id: model.modelInstanceId, label: model.label },
        ],
        searchable: true,
      },
      identity: {
        domain: "physics",
        icon: BookOpen,
        title: (d) => d.label,
        renameFieldKey: "label",
        kindLabel: manifest?.title ?? "Analytical Model",
        entityId: model.modelInstanceId,
        statePill: () =>
          isBlockedReadOnly
            ? { tone: "err" as const, label: migration ? "Migration required" : "Read-only (Incompatible)" }
            : {
                tone: modelStatusTone(model.status),
                label: modelStatusLabel(model.status),
              },
      },
      facts: () => [
        { id: "model", label: "Model", value: model.modelId },
        { id: "version", label: "Version", value: model.modelVersion },
        ...(compatibilityReport
          ? [
              {
                id: "record-compatibility",
                label: "Record compatibility",
                value: formatRecordCompatibilityStatusLabel(compatibilityReport.status),
              },
            ]
          : []),
        { id: "mode", label: "Mode", value: model.executionMode },
        ...(model.computeRevision > 0
          ? [{ id: "rev", label: "Revision", value: `r${model.computeRevision}` }]
          : []),
      ],
      notices: () => notices,
      sections,
      commitBar: {
        mode: "immediate",
        statusMessage: () =>
          isBlockedReadOnly
            ? "Saved record preserved read-only — recomputation is blocked."
            : model.status === "running"
              ? "Evaluating analytical model…"
              : model.status === "ready"
                ? `Evaluated at revision r${model.computeRevision}.`
                : model.status === "stale"
                  ? "SI parameters changed since last Evaluate."
                  : "Standalone analytical model — no simulation session required.",
        actions: [
          ...(migration ? [{
            id: "migrate-model",
            label: "Create migrated copy",
            variant: "primary" as const,
            onRun: async () => {
              if (!migration.migratedModelId || !migration.migratedModelVersion ||
                  !migration.migratedFormulationId || !migration.migratedContractVersion ||
                  !migration.migratedParametersSi || !migration.migratedEnabledEffects) return;
              workspace.createAnalyticalModelInstance({
                modelId: migration.migratedModelId,
                modelVersion: migration.migratedModelVersion,
                contractVersion: migration.migratedContractVersion,
                formulationId: migration.migratedFormulationId,
                draftParams: migration.migratedParametersSi,
                enabledEffects: migration.migratedEnabledEffects,
                label: `${model.label} (Migrated)`,
                folderId: model.folderId,
                samplingSpec: model.samplingSpec,
                recordCompatibility: migration,
                preservedOriginalRecord: model.preservedOriginalRecord ?? { ...model },
              });
            },
          }] : []),
          {
            id: "evaluate-model",
            label: "Evaluate",
            icon: Play,
            variant: "primary",
            disabledReason: () =>
              isBlockedReadOnly
                ? (compatibilityReport?.reason ??
                  "Saved record is read-only and blocked from recomputation.")
                : null,
            onRun: async (ctx) => {
              if (isBlockedReadOnly) return;
              if (onEvaluate) {
                await onEvaluate(model);
              } else {
                ctx.notify("Evaluate queued", model.label);
              }
            },
          },
          {
            id: "revert-model",
            label: "Revert",
            icon: RotateCcw,
            variant: "secondary",
            disabledReason: () =>
              configurationLockReason() ?? (model.committedParams ? null : "No committed model parameters to revert to."),
            onRun: async () => {
              workspace.revertAnalyticalModel(model.modelInstanceId);
            },
          },
          {
            id: "copy-model-python",
            label: "Copy Python",
            icon: Code2,
            variant: "outline",
            disabledReason: () =>
              !manifest || isBlockedReadOnly ? "Resolve model compatibility before export." : null,
            onRun: async (ctx) => {
              if (!manifest || isBlockedReadOnly) return;
              const request = buildEvaluateRequestForModel(model, manifest);
              const code = generateAnalyticalStudyPythonScript(manifest, {
                modelId: model.modelId,
                modelVersion: model.modelVersion,
                formulationId: request.formulation_id,
                enabledEffects: model.enabledEffects,
                parametersSi: effectiveParamsSi,
                quantity: request.quantity,
                sampling: request.sampling ?? {},
                presetId: model.presetId ?? null,
                fitParameterModes: model.fitParameterModes,
              });
              if (typeof navigator === "undefined" || !navigator.clipboard?.writeText) {
                ctx.notify("Clipboard unavailable", model.label);
                return;
              }
              try {
                await navigator.clipboard.writeText(code);
                ctx.notify("Copied Python script", model.label);
              } catch {
                ctx.notify("Could not copy Python script", model.label);
              }
            },
          },
        ],
      },
    };
  }, [compatibilityReport, effectiveParamsSi, isBlockedReadOnly, lockConfiguration, manifest, migration, model, onEvaluate, workspace]);

  return (
    <InspectorTemplate
      baseline={draft}
      dirtyFields={EMPTY_SET}
      draft={draft}
      invalidFields={EMPTY_ERRORS}
      selection={selection}
      spec={spec}
      touchedFields={EMPTY_SET}
      onFieldChange={handleFieldChange}
      onFieldTouch={() => undefined}
      onRevertField={() => undefined}
    />
  );
}

interface FolderInspectorDraft {
  readonly label: string;
}

export function AnalyzeFolderInspector({
  folder,
  childCount,
  workspace,
}: {
  readonly folder: AnalysisFolderNode;
  readonly childCount: number;
  readonly workspace: AnalyzeWorkspaceStore;
}) {
  const draft = useMemo<FolderInspectorDraft>(() => ({ label: folder.label }), [folder.label]);
  const selection = useMemo<Selection>(
    () => ({
      kind: "results.root",
      nodeId: `analyze:folder:${folder.folderId}`,
      label: folder.label,
      objectId: null,
      ref: null,
      moduleSource: "analysis-plots",
    }),
    [folder.folderId, folder.label],
  );

  const spec = useMemo<InspectorSpec<FolderInspectorDraft>>(
    () => ({
      id: "analyze-folder-inspector",
      header: {
        breadcrumbs: [
          { id: "analyze-root", label: "Analyze" },
          { id: folder.folderId, label: folder.label },
        ],
        searchable: false,
        deleteAction: {
          label: "Delete folder",
          confirmTitle: `Delete folder "${folder.label}"?`,
          confirmDescription:
            "Deleting this folder moves its contained analyses one level up without deleting any instances.",
          onDelete: () => {
            workspace.deleteFolder(folder.folderId);
          },
        },
      },
      identity: {
        domain: "definition",
        icon: Folder,
        title: (d) => d.label,
        renameFieldKey: "label",
        kindLabel: "Analysis Folder",
        entityId: folder.folderId,
        statePill: () => ({ tone: "neutral", label: `${childCount} items` }),
      },
      facts: () => [
        { id: "section", label: "Section", value: folder.section },
        { id: "items", label: "Direct items", value: String(childCount) },
      ],
      sections: [
        {
          id: "folder-info",
          title: "Organization",
          icon: Folder,
          defaultOpen: true,
          rows: [
            {
              type: "readonly",
              label: "Behavior",
              format: () => "Visual grouping only (no source or execution side effects).",
            },
          ],
        },
      ],
      commitBar: {
        mode: "readOnly",
        statusMessage: () => "Rename applies directly to the Analyze Tree.",
      },
    }),
    [childCount, folder, workspace],
  );

  return (
    <InspectorTemplate
      baseline={draft}
      dirtyFields={EMPTY_SET}
      draft={draft}
      invalidFields={EMPTY_ERRORS}
      selection={selection}
      spec={spec}
      touchedFields={EMPTY_SET}
      onFieldChange={(key, value) => {
        if (key === "label" && typeof value === "string") {
          workspace.renameFolder(folder.folderId, value);
        }
      }}
      onFieldTouch={() => undefined}
      onRevertField={() => undefined}
    />
  );
}

interface ReferenceInspectorDraft {
  readonly visible: boolean;
  readonly lineStyle: AnalyticalLineStyle;
}

export function AnalyzeReferenceInspector({
  instance,
  reference,
  workspace,
}: {
  readonly instance: AnalysisInstance;
  readonly reference: AnalyticalReferenceBinding;
  readonly workspace: AnalyzeWorkspaceStore;
}) {
  const draft = useMemo<ReferenceInspectorDraft>(
    () => ({
      visible: reference.presentation.visible,
      lineStyle: reference.presentation.lineStyle ?? "dashed",
    }),
    [reference],
  );

  const selection = useMemo<Selection>(
    () => ({
      kind: "results.postprocessing.definition",
      nodeId: `analyze:ref:${instance.instanceId}:${reference.referenceId}`,
      label: reference.label,
      objectId: null,
      ref: null,
      moduleSource: "analysis-plots",
    }),
    [instance.instanceId, reference.label, reference.referenceId],
  );

  const spec = useMemo<InspectorSpec<ReferenceInspectorDraft>>(
    () => ({
      id: "analyze-reference-inspector",
      header: {
        breadcrumbs: [
          { id: "analyze-root", label: "Analyze" },
          { id: instance.instanceId, label: instance.label },
          { id: reference.referenceId, label: reference.label },
        ],
        searchable: false,
        deleteAction: {
          label: "Detach reference",
          confirmTitle: `Detach "${reference.label}"?`,
          confirmDescription:
            "Detaches this analytical reference from the host analysis without deleting the source model.",
          onDelete: () => {
            workspace.detachAnalyticalReference(
              instance.instanceId,
              reference.referenceId,
            );
          },
        },
      },
      identity: {
        domain: "physics",
        icon: Link2,
        title: () => reference.label,
        kindLabel: `Analytical Reference (${reference.bindingMode})`,
        entityId: reference.referenceId,
        statePill: () => ({
          tone:
            reference.status === "ready"
              ? "ok"
              : reference.status === "stale"
                ? "stale"
                : reference.status === "error"
                  ? "err"
                  : "neutral",
          label: reference.status,
        }),
      },
      facts: () => [
        { id: "mode", label: "Binding", value: reference.bindingMode },
        { id: "quantity", label: "Quantity", value: reference.quantityKind },
        ...(reference.applicabilityStatus !== "unknown"
          ? [{ id: "app", label: "Applicability", value: reference.applicabilityStatus }]
          : []),
      ],
      sections: [
        {
          id: "ref-presentation",
          title: "Overlay Display",
          icon: Eye,
          live: true,
          defaultOpen: true,
          rows: [
            { type: "switch", key: "visible", label: "Visible on plot" },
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
        },
      ],
      commitBar: {
        mode: "liveViewport",
        statusMessage: "Presentation updates apply immediately without marking results stale.",
        hasOverrides: () => false,
        onResetDisplay: () => {
          workspace.updateReferencePresentation(
            instance.instanceId,
            reference.referenceId,
            { visible: true, lineStyle: "dashed" },
          );
        },
      },
    }),
    [instance.instanceId, instance.label, reference, workspace],
  );

  return (
    <InspectorTemplate
      baseline={draft}
      dirtyFields={EMPTY_SET}
      draft={draft}
      invalidFields={EMPTY_ERRORS}
      selection={selection}
      spec={spec}
      touchedFields={EMPTY_SET}
      onFieldChange={(key, value) => {
        if (key === "visible" && typeof value === "boolean") {
          workspace.updateReferencePresentation(
            instance.instanceId,
            reference.referenceId,
            { visible: value },
          );
        } else if (
          key === "lineStyle" &&
          (value === "solid" || value === "dashed" || value === "dotted")
        ) {
          workspace.updateReferencePresentation(
            instance.instanceId,
            reference.referenceId,
            { lineStyle: value },
          );
        }
      }}
      onFieldTouch={() => undefined}
      onRevertField={() => undefined}
    />
  );
}

function solverStatusTone(status: SolverResultStageNode["status"]): InspectorTone {
  switch (status) {
    case "ready":
      return "ok";
    case "running":
      return "live";
    case "stale":
    case "partial":
      return "stale";
    case "failed":
      return "err";
    case "pending":
    case "unavailable":
      return "neutral";
  }
}

export function AnalyzeSolverResultInspector({
  stage,
  activeProductId,
  workspace,
}: {
  readonly stage: SolverResultStageNode;
  readonly activeProductId: string | null;
  readonly workspace: AnalyzeWorkspaceStore;
}) {
  const activeProduct = useMemo(
    () =>
      stage.products.find((p) => p.productId === activeProductId) ??
      stage.products.find((p) => p.status !== "unavailable") ??
      stage.products[0] ??
      null,
    [activeProductId, stage.products],
  );

  const draft = useMemo(
    () => ({
      productId: activeProduct?.productId ?? "",
    }),
    [activeProduct?.productId],
  );

  const selection = useMemo<Selection>(
    () => ({
      kind: "results.root",
      nodeId: `analyze:solver:${stage.nodeId}`,
      label: stage.label,
      objectId: null,
      ref: null,
      moduleSource: "analysis-plots",
    }),
    [stage.label, stage.nodeId],
  );

  const spec = useMemo<InspectorSpec<{ readonly productId: string }>>(
    () => ({
      id: "analyze-solver-result-inspector",
      header: {
        breadcrumbs: [
          { id: "analyze-root", label: "Analyze" },
          { id: "solver-results", label: "Solver Results" },
        ],
        searchable: false,
      },
      identity: {
        domain: "study",
        icon: Sparkles,
        title: () => stage.label,
        kindLabel: stage.isArchiveBacked
          ? `Archive Solver Result (${stage.stageKind})`
          : `Study Stage (${stage.stageKind})`,
        entityId: stage.stageId,
        statePill: () => ({
          tone: solverStatusTone(stage.status),
          label: stage.status,
        }),
      },
      facts: () => [
        { id: "stage-id", label: "Stage ID", value: stage.stageId },
        { id: "retention", label: "Field retention", value: stage.fieldRetentionPolicy },
        ...(stage.isMultiK ? [{ id: "multi-k", label: "Wavevectors", value: "Multi-k" }] : []),
        ...(stage.artifactId ? [{ id: "artifact", label: "Artifact", value: stage.artifactId }] : []),
      ],
      sections: [
        {
          id: "solver-products",
          title: "Products & Views",
          icon: Eye,
          defaultOpen: true,
          rows: [
            ...(stage.products.length > 0
              ? [
                  {
                    type: "select" as const,
                    key: "productId" as const,
                    label: "Active view",
                    options: stage.products.map((p) => ({
                      value: p.productId,
                      label:
                        p.status === "unavailable"
                          ? `${p.label} (Unavailable)`
                          : p.label,
                    })),
                  },
                ]
              : []),
            {
              type: "readonly",
              label: "Status",
              format: () =>
                activeProduct?.unavailableReason ??
                stage.statusReason ??
                "Ready for read-only inspection (zero re-solve).",
            },
          ],
        },
      ],
      commitBar: {
        mode: "readOnly",
        statusMessage: () =>
          stage.status === "pending"
            ? "Configured in Study — run Solve in Study to populate results."
            : "Read-only solver output. Add a Postprocessing instance for new transforms.",
      },
    }),
    [activeProduct?.unavailableReason, stage],
  );

  return (
    <InspectorTemplate
      baseline={draft}
      dirtyFields={EMPTY_SET}
      draft={draft}
      invalidFields={EMPTY_ERRORS}
      selection={selection}
      spec={spec}
      touchedFields={EMPTY_SET}
      onFieldChange={(key, value) => {
        if (key === "productId" && typeof value === "string") {
          workspace.select({
            kind: "solver-result",
            sourceId: stage.sourceId,
            stageId: stage.stageId,
            productId: value,
          });
        }
      }}
      onFieldTouch={() => undefined}
      onRevertField={() => undefined}
    />
  );
}

export function AnalyzeEmptyInspector() {
  const emptyDraft = useMemo(() => ({}), []);
  const selection = useMemo<Selection>(
    () => ({
      kind: "results.root",
      nodeId: "analyze:empty",
      label: "Analyze Studio",
      objectId: null,
      ref: null,
      moduleSource: "analysis-plots",
    }),
    [],
  );

  const spec = useMemo<InspectorSpec<Record<string, never>>>(
    () => ({
      id: "analyze-empty-inspector",
      header: {
        breadcrumbs: [{ id: "analyze-root", label: "Analyze" }],
        searchable: false,
      },
      identity: {
        domain: "study",
        icon: Sparkles,
        title: () => "Analyze Studio",
        kindLabel: "Workspace",
        statePill: () => ({ tone: "neutral", label: "Idle" }),
      },
      facts: () => [],
      sections: [
        {
          id: "empty-guide",
          title: "Selection",
          icon: Sparkles,
          defaultOpen: true,
          rows: [
            {
              type: "readonly",
              label: "Next step",
              format: () =>
                "Select a Data Source, Analytical Model, or Analysis Instance in Analyze Tree.",
            },
          ],
        },
      ],
      commitBar: {
        mode: "readOnly",
        statusMessage: () => "No active Analyze Tree selection.",
      },
    }),
    [],
  );

  return (
    <InspectorTemplate
      baseline={emptyDraft}
      dirtyFields={EMPTY_SET}
      draft={emptyDraft}
      invalidFields={EMPTY_ERRORS}
      selection={selection}
      spec={spec}
      touchedFields={EMPTY_SET}
      onFieldChange={() => undefined}
      onFieldTouch={() => undefined}
      onRevertField={() => undefined}
    />
  );
}
