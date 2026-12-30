"use client";

import {
  Activity,
  Database,
  Layers,
  SlidersHorizontal,
} from "lucide-react";
import { useMemo } from "react";

import type {
  AnalysisSource,
  AnalyzeWorkspaceStore,
  SourceInspectionRecord,
} from "@/kernel/analysis";
import type { Selection } from "@/kernel/selection/selectionTypes";

import {
  InspectorTemplate,
  type InspectorFact,
  type InspectorNotice,
  type InspectorSectionSpec,
  type InspectorSpec,
} from "../../../template";

export interface AnalyzeSourceInspectorProps {
  readonly source: AnalysisSource;
  readonly inspection?: SourceInspectionRecord | null;
  readonly revision?: string | null;
  readonly workspace: AnalyzeWorkspaceStore;
}

interface SourceInspectorDraft {
  readonly label: string;
}

const EMPTY_SET: ReadonlySet<string> = new Set();
const EMPTY_ERRORS: ReadonlyMap<string, string> = new Map();

function formatSourceKindLabel(kind: AnalysisSource["kind"]): string {
  switch (kind) {
    case "active-study":
      return "Active study";
    case "saved-run":
      return "Saved run";
    case "folder-batch":
      return "Folder batch";
    case "standalone-file":
      return "Standalone file";
  }
}

function formatFrequencyHz(hz: number): string {
  if (!Number.isFinite(hz)) return "";
  if (hz >= 1e12) return `${(hz / 1e12).toFixed(2)} THz`;
  if (hz >= 1e9) return `${(hz / 1e9).toFixed(2)} GHz`;
  if (hz >= 1e6) return `${(hz / 1e6).toFixed(2)} MHz`;
  return `${hz.toFixed(1)} Hz`;
}

function formatTimeStepS(dtS: number): string {
  if (!Number.isFinite(dtS)) return "";
  if (dtS < 1e-12) return `${(dtS * 1e15).toFixed(2)} fs`;
  if (dtS < 1e-9) return `${(dtS * 1e12).toFixed(3)} ps`;
  if (dtS < 1e-6) return `${(dtS * 1e9).toFixed(3)} ns`;
  return `${dtS.toExponential(2)} s`;
}

/**
 * Canonical 8-slot `InspectorTemplate` view for a selected `Data Source` in Analyze Tree (Spec 36 §2).
 *
 * Displays dt, Nyquist frequency, and k_max strictly from confirmed inspection metadata
 * and warns explicitly when a trajectory uses an assumed time scale (e.g. `assumed_1ps`).
 */
export function AnalyzeSourceInspector({
  source,
  inspection = null,
  revision = null,
}: AnalyzeSourceInspectorProps) {
  const draft = useMemo<SourceInspectorDraft>(() => ({ label: source.label }), [source.label]);

  const selection = useMemo<Selection>(
    () => ({
      kind: "results.run",
      nodeId: `analyze:source:${source.id}`,
      label: source.label,
      objectId: null,
      ref: null,
      moduleSource: "analysis-plots",
    }),
    [source.id, source.label],
  );

  const spec = useMemo<InspectorSpec<SourceInspectorDraft>>(() => {
    const meta = inspection?.metadata;
    const isPartial = Boolean(
      inspection?.isPartial ||
        (source.kind === "active-study" &&
          (source.status === "running" || source.status === "partial")),
    );
    const datasets = inspection?.datasets ?? [];
    const confirmedRev = revision ?? inspection?.inspectedRevision ?? null;
    const sourceDiscretization =
      source.kind === "active-study" || source.kind === "saved-run"
        ? source.discretization
        : undefined;
    const methodLabel =
      sourceDiscretization === "fem"
        ? "FEM"
        : sourceDiscretization === "fdm"
          ? "FDM"
          : inspection?.capabilities?.discretization === "fem"
            ? "FEM"
            : inspection?.capabilities?.discretization === "fdm"
              ? "FDM"
              : null;

    const facts: InspectorFact[] = [
      { id: "kind", label: "Source", value: formatSourceKindLabel(source.kind) },
      ...(methodLabel ? [{ id: "method", label: "Method", value: methodLabel }] : []),
      ...(confirmedRev ? [{ id: "rev", label: "Revision", value: confirmedRev }] : []),
      ...(datasets.length > 0
        ? [{ id: "datasets", label: "Datasets", value: String(datasets.length) }]
        : []),
    ];

    const notices: InspectorNotice<SourceInspectorDraft>[] = [];
    if (inspection?.status === "error") {
      notices.push({
        id: "inspection-error",
        tone: "err",
        title: "Metadata inspection failed",
        text: inspection.errorMessage ?? "Unable to read source metadata.",
      });
    }
    if (isPartial) {
      notices.push({
        id: "partial-source",
        tone: "warn",
        title: "Partial dataset",
        text: "Source contains in-progress or partial output. Methods requiring completed data stay gated.",
      });
    }
    if (meta?.timeScaleAssumed) {
      notices.push({
        id: "assumed-time-scale",
        tone: "warn",
        title: `Assumed time scale (${meta.timeScaleAssumed})`,
        text: "Physical sample spacing was not confirmed in the archive. Verify time units before quantitative frequency comparison.",
      });
    }
    if (inspection?.isSynthetic) {
      notices.push({
        id: "synthetic-source",
        tone: "warn",
        title: "Synthetic fallback preview",
        text: "Synthetic previews cannot be used in quantitative comparisons, fits, exports, or pinned references.",
      });
    }

    const identityRows: InspectorSectionSpec<SourceInspectorDraft>["rows"] = [
      {
        type: "readonly",
        label: "Source kind",
        format: () => formatSourceKindLabel(source.kind),
      },
      ...(source.kind === "active-study" || source.kind === "saved-run"
        ? [
            {
              type: "readonly" as const,
              label: "Run ID",
              mono: true,
              format: () => source.runId,
              copyText: () => source.runId,
            },
          ]
        : []),
      ...(source.kind === "active-study" && source.stageId
        ? [
            {
              type: "readonly" as const,
              label: "Stage",
              mono: true,
              format: () => source.stageId ?? "",
            },
          ]
        : []),
      ...(source.kind === "standalone-file"
        ? [
            {
              type: "readonly" as const,
              label: "File path",
              mono: true,
              format: () => source.path,
              copyText: () => source.path,
            },
          ]
        : source.kind === "folder-batch"
          ? [
              {
                type: "readonly" as const,
                label: "Folder path",
                mono: true,
                format: () => source.rootPath,
                copyText: () => source.rootPath,
              },
              {
                type: "readonly" as const,
                label: "Members",
                format: () => String(source.memberPaths.length),
              },
            ]
          : source.kind === "saved-run" && source.folderPath
            ? [
                {
                  type: "readonly" as const,
                  label: "Folder path",
                  mono: true,
                  format: () => source.folderPath ?? "",
                  copyText: () => source.folderPath ?? "",
                },
              ]
            : []),
      {
        type: "readonly",
        label: "Completeness",
        format: () => (isPartial ? "Partial" : "Complete"),
      },
    ];

    const samplingRows: InspectorSectionSpec<SourceInspectorDraft>["rows"] = [
      ...(meta?.dtS != null && Number.isFinite(meta.dtS)
        ? [
            {
              type: "readonly" as const,
              label: "Time step Δt",
              format: () => formatTimeStepS(meta.dtS!),
            },
          ]
        : []),
      ...(meta?.nyquistHz != null && Number.isFinite(meta.nyquistHz)
        ? [
            {
              type: "readonly" as const,
              label: "Nyquist frequency",
              format: () => formatFrequencyHz(meta.nyquistHz!),
            },
          ]
        : []),
      ...(meta?.kMaxRadPerM != null && Number.isFinite(meta.kMaxRadPerM)
        ? [
            {
              type: "readonly" as const,
              label: "Max wavevector k_max",
              format: () => `${(meta.kMaxRadPerM! / 1e6).toFixed(2)} rad/µm`,
            },
          ]
        : []),
      ...(meta?.sampleCount != null
        ? [
            {
              type: "readonly" as const,
              label: "Samples",
              format: () => String(meta.sampleCount),
            },
          ]
        : []),
      ...(meta?.axes && meta.axes.length > 0
        ? [
            {
              type: "readonly" as const,
              label: "Confirmed axes",
              format: () => meta.axes!.join(", "),
            },
          ]
        : []),
      ...(meta?.domainCount != null
        ? [
            {
              type: "readonly" as const,
              label: "Available domains",
              format: () => String(meta.domainCount),
            },
          ]
        : []),
    ];

    const sections: InspectorSectionSpec<SourceInspectorDraft>[] = [
      {
        id: "source-provenance",
        title: "Origin & Provenance",
        icon: Database,
        defaultOpen: true,
        rows: identityRows,
      },
      ...(samplingRows.length > 0
        ? [
            {
              id: "source-sampling",
              title: "Confirmed Sampling & Axes",
              icon: Activity,
              defaultOpen: true,
              rows: samplingRows,
            },
          ]
        : []),
      {
        id: "source-datasets",
        title: "Published Datasets",
        icon: Layers,
        defaultOpen: true,
        summary: () => `${datasets.length} published`,
        rows:
          datasets.length > 0
            ? datasets.map((ds) => ({
                type: "readonly" as const,
                label: ds.label,
                format: () => `${ds.kind} (rev ${ds.revision})`,
              }))
            : [],
        emptyState: () =>
          datasets.length === 0
            ? {
                icon: SlidersHorizontal,
                title:
                  inspection?.status === "inspecting"
                    ? "Inspecting datasets"
                    : "No datasets cataloged",
                description:
                  inspection?.status === "inspecting"
                    ? "Reading source metadata without running computations."
                    : "Add an analysis from the catalog or inspect this source to discover available datasets.",
              }
            : null,
      },
    ];

    return {
      id: "analyze-source-inspector",
      header: {
        breadcrumbs: [
          { id: "analyze-root", label: "Analyze" },
          { id: "sources-root", label: "Data Sources" },
          { id: source.id, label: source.label },
        ],
        searchable: true,
      },
      identity: {
        domain: "study",
        icon: Database,
        title: () => source.label,
        kindLabel: "Data Source",
        entityId: source.id,
        statePill: () => {
          if (inspection?.status === "error") return { tone: "err", label: "Error" };
          if (inspection?.status === "inspecting") return { tone: "info", label: "Inspecting" };
          if (isPartial) return { tone: "warn", label: "Partial" };
          return { tone: "ok", label: "Ready" };
        },
      },
      facts: () => facts,
      notices: () => notices,
      sections,
      commitBar: {
        mode: "readOnly",
        statusMessage: () => "Data source metadata is read-only.",
      },
    };
  }, [inspection, revision, source]);

  return (
    <InspectorTemplate
      baseline={draft}
      dirtyFields={EMPTY_SET}
      draft={draft}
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
