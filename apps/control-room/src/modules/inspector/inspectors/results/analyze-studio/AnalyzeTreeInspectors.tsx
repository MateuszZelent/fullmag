"use client";

import {
  Eye,
  Folder,
  Link2,
  Sparkles,
} from "lucide-react";
import { useMemo } from "react";

import type {
  AnalysisFolderNode,
  AnalysisInstance,
  AnalyticalLineStyle,
  AnalyticalReferenceBinding,
  AnalyzeWorkspaceStore,
  SolverResultStageNode,
} from "@/kernel/analysis";
import type { Selection } from "@/kernel/selection/selectionTypes";

import { InspectorTemplate, type InspectorSpec, type InspectorTone } from "../../../template";

const EMPTY_SET: ReadonlySet<string> = new Set();
const EMPTY_ERRORS: ReadonlyMap<string, string> = new Map();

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

export function AnalyzeSpectrumInspector({ instance, source, revision, status, stale }: {
  readonly instance: AnalysisInstance;
  readonly source: string;
  readonly revision: string | null;
  readonly status: string;
  readonly stale: boolean;
}) {
  const draft = useMemo(() => ({ label: instance.label }), [instance.label]);
  const selection = useMemo<Selection>(() => ({
    kind: "results.root", nodeId: `analyze:instance:${instance.instanceId}`,
    label: instance.label, objectId: null, ref: null, moduleSource: "analysis-plots",
  }), [instance.instanceId, instance.label]);
  const spec = useMemo<InspectorSpec<typeof draft>>(() => ({
    id: "analyze-spectrum-inspector",
    header: {
      breadcrumbs: [{ id: "analyze-root", label: "Analyze" }, { id: instance.instanceId, label: instance.label }],
      searchable: false,
    },
    identity: {
      domain: "study", icon: Link2, title: (value) => value.label,
      kindLabel: "Spectrum view", entityId: instance.instanceId,
      statePill: () => ({ tone: stale ? "stale" : "neutral", label: status }),
    },
    facts: () => [
      { id: "input", label: "Input", value: source },
      { id: "revision", label: "Revision", value: revision ? `r${revision}` : "Unbound" },
    ],
    sections: [{
      id: "spectrum-input", title: "Spectrum", icon: Link2, defaultOpen: true,
      rows: [{ type: "readonly", label: "Transform", format: () =>
        instance.moduleId === "analysis.resonance" ? "Temporal FFT" : "Space-Time FFT" }],
    }],
    commitBar: { mode: "readOnly", statusMessage: () => "Edit the transform in the input analysis." },
  }), [instance, revision, source, stale, status]);

  return (
    <InspectorTemplate
      baseline={draft} draft={draft} dirtyFields={EMPTY_SET} invalidFields={EMPTY_ERRORS}
      selection={selection} spec={spec} touchedFields={EMPTY_SET}
      onFieldChange={() => undefined} onFieldTouch={() => undefined} onRevertField={() => undefined}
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
        ...(typeof stage.metadata?.modeCount === "number"
          ? [{ id: "mode-count", label: "Requested modes", value: String(stage.metadata.modeCount) }]
          : []),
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
