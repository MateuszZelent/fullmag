"use client";

import {
  Download,
  ExternalLink,
  FileOutput,
  GitCommit,
} from "lucide-react";
import {
  useCallback,
  useContext,
  useMemo,
  useState,
} from "react";

import {
  buildActiveStudySourceId,
  OPEN_ANALYZE_FOR_SOURCE_COMMAND_ID,
} from "@/kernel/analysis";
import { KernelContext } from "@/kernel/KernelContext";
import { createCommandContext } from "@/kernel/commands/commandContext";
import { Button } from "@/shared/ui/Button";
import { EmptyState } from "@/shared/ui/EmptyState";
import type { InspectorPanelProps } from "../../../inspectorTypes";
import type { InspectorSpec } from "../../../template";
import { FrequencyDomainExportsInspectorPanel } from "../frequency-domain";
import { ConnectedInspectorSpec } from "../../../panels/study/ConnectedInspectorSpec";
import type { PostprocessingInspectorModel } from "../../../panels/physics-first/postprocessingInspectorModel";

export interface EmptyPostprocessingDraft {
  componentIndex: string;
}

export const DEFAULT_POSTPROCESSING_DRAFT: EmptyPostprocessingDraft = {
  componentIndex: "0",
};

const LEGACY_UNPUBLISHED_TOKEN_RE = /^(?:unavail\w*|unkn\w*|n\/a)$/i;

function sanitizePlaceholderText(value: string | null | undefined): string {
  if (value === null || value === undefined) return "—";
  const trimmed = value.trim();
  if (!trimmed || LEGACY_UNPUBLISHED_TOKEN_RE.test(trimmed)) {
    return "—";
  }
  return value;
}

export function scopeForPostprocessingSelection(
  selection: InspectorPanelProps["selection"],
): "definition" | "root" {
  return selection.ref?.type === "postprocessing"
    ? selection.ref.scope
    : selection.kind?.endsWith(".root")
      ? "root"
      : "definition";
}

function slugifyExportName(raw: string): string {
  const cleaned = raw
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "");
  return cleaned || "fullmag-postprocessing";
}

function escapeCsvCell(value: string): string {
  return `"${value.replaceAll('"', '""')}"`;
}

/**
 * Triggers a real browser file download via `Blob` + `URL.createObjectURL`,
 * falling back to clipboard copy in headless/SSR environments without DOM anchors.
 */
function downloadTextArtifact(
  filename: string,
  payload: string,
  mimeType: string,
): "downloaded" | "copied" {
  if (
    typeof document !== "undefined" &&
    typeof Blob !== "undefined" &&
    typeof URL !== "undefined" &&
    typeof URL.createObjectURL === "function"
  ) {
    const blob = new Blob([payload], { type: mimeType });
    const href = URL.createObjectURL(blob);
    const anchor = document.createElement("a");
    anchor.href = href;
    anchor.download = filename;
    anchor.rel = "noopener";
    document.body.appendChild(anchor);
    anchor.click();
    anchor.remove();
    URL.revokeObjectURL(href);
    return "downloaded";
  }
  if (typeof navigator !== "undefined") {
    void navigator.clipboard?.writeText(payload).catch(() => undefined);
  }
  return "copied";
}

export function PostprocessingModelInspectorView({
  emptyDescription,
  emptyTitle,
  hostFrequencyDomainExports = false,
  icon,
  idPrefix,
  model,
  scope,
  selection,
}: {
  emptyDescription?: string;
  emptyTitle?: string;
  hostFrequencyDomainExports?: boolean;
  icon: InspectorSpec<EmptyPostprocessingDraft>["identity"]["icon"];
  idPrefix: string;
  model: PostprocessingInspectorModel;
  scope: "definition" | "root";
  selection: InspectorPanelProps["selection"];
}) {
  const kernel = useContext(KernelContext);
  const postRef = selection.ref?.type === "postprocessing" ? selection.ref : null;
  const fdRef = selection.ref?.type === "frequency-domain" ? selection.ref : null;
  const isPublished = model.status.availability === "available";
  const [exportStatus, setExportStatus] = useState<string | null>(null);

  const openInAnalysis = useCallback(() => {
    if (!kernel) return;
    const sessionId = kernel.api?.getActiveSessionId?.() ?? "current";
    const runId = fdRef?.analysisRunId ?? "current";
    const activeSource = kernel.analysisContext?.get().activeSource ?? {
      kind: "active-study" as const,
      id: buildActiveStudySourceId({
        apiBaseUrl: kernel.api?.getBaseUrl?.() ?? null,
        sessionId,
        sessionScopeKey: kernel.api?.getSessionScopeKey?.() ?? null,
        runId,
      }),
      sessionId,
      runId,
      status: "completed" as const,
      label: model.title,
    };
    if (kernel.commands?.get?.(OPEN_ANALYZE_FOR_SOURCE_COMMAND_ID)) {
      void kernel.commands.execute(
        OPEN_ANALYZE_FOR_SOURCE_COMMAND_ID,
        createCommandContext("inspector", kernel, {
          input: {
            source: activeSource,
            moduleId: "analysis.fft-spectrum",
          },
          sourceDetail: idPrefix,
        }),
      );
      return;
    }
    kernel.layout?.setActiveViewportMainModule?.("analysis-plots");
    kernel.layout?.setFocusedSlot?.("viewport-main");
  }, [fdRef?.analysisRunId, idPrefix, kernel, model.title]);

  const exportFormatPayload = useCallback(
    (format: "csv" | "json" | "parquet") => {
      const baseSlug = slugifyExportName(
        postRef?.ownerId ?? selection.nodeId ?? model.title,
      );
      const record = {
        breadcrumbs: model.breadcrumbs,
        export_format: format,
        exported_at_iso: new Date().toISOString(),
        node_id: selection.nodeId,
        owner: postRef
          ? `${postRef.ownerKind ?? ""}:${postRef.ownerId ?? ""}`
          : null,
        properties: Object.fromEntries(
          model.properties.map((p) => [
            p.label,
            sanitizePlaceholderText(p.value),
          ]),
        ),
        provenance: Object.fromEntries(
          model.provenance.map((p) => [
            p.label,
            sanitizePlaceholderText(p.value),
          ]),
        ),
        resource_ref: postRef?.resourceRef ?? fdRef?.resourceRef ?? null,
        title: model.title,
      };

      if (format === "csv") {
        const lines = [
          "section,field,value",
          ...model.properties.map(
            (p) =>
              `${escapeCsvCell("property")},${escapeCsvCell(p.label)},${escapeCsvCell(sanitizePlaceholderText(p.value))}`,
          ),
          ...model.provenance.map(
            (p) =>
              `${escapeCsvCell("provenance")},${escapeCsvCell(p.label)},${escapeCsvCell(sanitizePlaceholderText(p.value))}`,
          ),
        ];
        const filename = `${baseSlug}.csv`;
        const outcome = downloadTextArtifact(
          filename,
          lines.join("\n"),
          "text/csv;charset=utf-8",
        );
        setExportStatus(
          outcome === "downloaded"
            ? `Downloaded ${filename}`
            : `Copied CSV data for ${model.title}`,
        );
        return;
      }

      const filename =
        format === "parquet"
          ? `${baseSlug}.parquet-manifest.json`
          : `${baseSlug}.json`;
      const outcome = downloadTextArtifact(
        filename,
        JSON.stringify(record, null, 2),
        "application/json;charset=utf-8",
      );
      setExportStatus(
        outcome === "downloaded"
          ? `Downloaded ${filename}`
          : `Copied ${format.toUpperCase()} descriptor`,
      );
    },
    [fdRef?.resourceRef, model, postRef, selection.nodeId],
  );

  const spec = useMemo<InspectorSpec<EmptyPostprocessingDraft>>(
    () => ({
      id: `${idPrefix}:${selection.nodeId ?? scope}`,
      header: {
        breadcrumbs: model.breadcrumbs.map((b, i) => ({ id: `b-${i}`, label: b })),
        ...(kernel
          ? {
              primaryHeaderAction: {
                label: "Open in Analyze → Postprocess",
                icon: ExternalLink,
                onRun: () => openInAnalysis(),
              },
            }
          : {}),
        extraMenuActions: [
          {
            id: "export-csv",
            label: "Download CSV",
            icon: Download,
            onSelect: () => exportFormatPayload("csv"),
          },
          {
            id: "export-json",
            label: "Download JSON Manifest",
            icon: Download,
            onSelect: () => exportFormatPayload("json"),
          },
          {
            id: "export-parquet",
            label: "Download Parquet Descriptor",
            icon: FileOutput,
            onSelect: () => exportFormatPayload("parquet"),
          },
        ],
      },
      identity: {
        domain: "physics",
        icon,
        title: () => model.title,
        kindLabel: `${model.physicalLabel} · ${model.methodLabel}`,
        entityId: postRef?.ownerId ?? selection.nodeId ?? undefined,
        statePill: () => ({
          tone: isPublished ? "ok" : "neutral",
          label: isPublished
            ? "Published"
            : sanitizePlaceholderText(model.status.execution),
        }),
      },
      facts: () => [
        { id: "scope", label: "Scope", value: scope },
        {
          id: "resource",
          label: "Resource",
          value: sanitizePlaceholderText(model.status.resource),
        },
        {
          id: "freshness",
          label: "Freshness",
          value: sanitizePlaceholderText(postRef?.freshness ?? "indexed"),
        },
      ],
      notices: () =>
        model.diagnostics.map((text, idx) => ({
          id: `diag-${idx}`,
          tone: "warn" as const,
          text,
        })),
      sections: [
        ...(hostFrequencyDomainExports &&
        kernel &&
        (fdRef !== null ||
          selection.kind === "results.frequency_domain.exports" ||
          Boolean(selection.nodeId?.includes("frequency-domain")))
          ? [
              {
                id: "fd-exports",
                title: "Frequency-Domain Export Bundle",
                icon: FileOutput,
                defaultOpen: true,
                rows: [
                  {
                    type: "custom" as const,
                    wide: true,
                    render: () => (
                      <FrequencyDomainExportsInspectorPanel
                        selection={selection}
                      />
                    ),
                  },
                ],
              },
            ]
          : []),
        {
          id: "properties",
          title:
            scope === "root"
              ? `${model.title} Catalog`
              : "Definition Properties",
          icon,
          defaultOpen: true,
          rows: [
            ...(scope === "root" && !postRef && emptyTitle && emptyDescription
              ? [
                  {
                    type: "custom" as const,
                    wide: true,
                    render: () => (
                      <EmptyState
                        description={emptyDescription}
                        heading={emptyTitle}
                        size="compact"
                      />
                    ),
                  },
                ]
              : []),
            ...(postRef
              ? [
                  {
                    type: "readonly" as const,
                    label: "Owner resource state",
                    format: () => model.status.resource,
                  },
                ]
              : []),
            ...model.properties.map((prop) => ({
              type: "readonly" as const,
              label: prop.label,
              mono: prop.mono,
              format: () => sanitizePlaceholderText(prop.value),
            })),
            {
              type: "readonly" as const,
              label: "Action policy",
              format: () => model.actionLabel,
            },
            {
              type: "custom" as const,
              wide: true,
              render: () => (
                <div className="grid gap-1.5">
                  <div
                    className="flex flex-wrap items-center gap-2"
                    role="group"
                    aria-label="Postprocessing actions"
                  >
                    <Button
                      size="sm"
                      type="button"
                      variant="primary"
                      onClick={openInAnalysis}
                    >
                      <ExternalLink aria-hidden="true" size={13} />
                      <span>Open in Analyze → Postprocess</span>
                    </Button>
                    <Button
                      size="sm"
                      type="button"
                      variant="secondary"
                      onClick={() => exportFormatPayload("csv")}
                    >
                      <Download aria-hidden="true" size={13} />
                      <span>Download CSV</span>
                    </Button>
                    <Button
                      size="sm"
                      type="button"
                      variant="secondary"
                      onClick={() => exportFormatPayload("json")}
                    >
                      <Download aria-hidden="true" size={13} />
                      <span>Download JSON</span>
                    </Button>
                    <Button
                      size="sm"
                      type="button"
                      variant="secondary"
                      onClick={() => exportFormatPayload("parquet")}
                    >
                      <FileOutput aria-hidden="true" size={13} />
                      <span>Download Parquet Descriptor</span>
                    </Button>
                  </div>
                  {exportStatus ? (
                    <p
                      className="m-0 text-fm-2xs text-fm-muted"
                      data-postprocessing-export-status="true"
                      role="status"
                    >
                      {exportStatus}
                    </p>
                  ) : null}
                </div>
              ),
            },
          ],
        },
        {
          id: "provenance",
          title: "Provenance & Revisions",
          icon: GitCommit,
          defaultOpen: scope === "definition",
          rows: [
            ...model.provenance.map((prop) => ({
              type: "readonly" as const,
              label: prop.label,
              mono: prop.mono,
              format: () => sanitizePlaceholderText(prop.value),
            })),
            {
              type: "readonly" as const,
              label: "Selection source",
              format: () => selection.moduleSource,
            },
          ],
        },
      ],
      commitBar: { mode: "readOnly" },
    }),
    [
      emptyDescription,
      emptyTitle,
      exportFormatPayload,
      exportStatus,
      fdRef,
      hostFrequencyDomainExports,
      icon,
      idPrefix,
      isPublished,
      kernel,
      model,
      openInAnalysis,
      postRef,
      scope,
      selection,
    ],
  );

  return (
    <ConnectedInspectorSpec
      baseline={DEFAULT_POSTPROCESSING_DRAFT}
      selection={selection}
      spec={spec}
    />
  );
}
