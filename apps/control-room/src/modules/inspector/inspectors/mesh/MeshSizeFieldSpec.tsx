"use client";

import { Layers, Ruler } from "lucide-react";
import { useMemo, type ReactNode } from "react";

import * as geometryLifecycleResources from "@/kernel/resources/geometryLifecycleResources";
import { useSessionStatusSelector } from "@/kernel/resources/useSessionStatus";
import {
  SpecInspectorHost,
  type InspectorPanelProps,
  type InspectorSpec,
} from "@/modules/inspector/shared";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";

import { sizeFieldParamSummary } from "../../panels/mesh-details/meshDetailsSectionUtils";
import {
  sanitizeMeshDisplayText,
  ThinFilmDiagnosticsSpecView,
} from "../../panels/mesh-details/MeshQualityAndHistorySpecViews";
import { LocalMeasurementView } from "./LocalMeasurementView";
import { asRecord, asString } from "./meshShared";

export interface SizeFieldsDraft {
  sourceFilter: string;
}

function sizeFieldStatus(field: Record<string, unknown>): string {
  const status = asString(field.status)?.toLowerCase();
  switch (status) {
    case "applied":
      return field.applied === false ? "Inconsistent status" : "Applied";
    case "requested":
      return "Requested";
    case "ignored":
    case "skipped":
      return "Skipped";
    case "rejected":
      return "Rejected";
    default:
      if (!status && field.applied === true) return "Applied";
      return sanitizeMeshDisplayText(field.status, "Not reported");
  }
}

export function MeshSizeFieldsInspectorSpecPanel({
  selection,
}: InspectorPanelProps): ReactNode {
  const sizeFieldsRes =
    geometryLifecycleResources.useMeshSharedDomainRealizedSizeFieldsResource();
  const activeBuild = geometryLifecycleResources.useMeshBuildCurrent();

  const currentRevision = useSessionStatusSelector(
    (state) => state.data?.resources?.mesh_revision ?? null,
  );
  const report = sizeFieldsRes.data;
  const payload = report?.realized_size_fields;
  const legacy = asRecord(report);
  const fields = payload?.fields ?? legacy?.fields ?? legacy?.size_fields;
  const emptyListRecorded = payload?.source === "workspace" ||
    payload?.source === "shared_domain_build_report";
  const stale =
    sizeFieldsRes.status === "stale" ||
    (currentRevision !== null && report != null && report.revision !== currentRevision);
  const loading = sizeFieldsRes.status === "loading" && !report;
  const unavailable =
    stale ||
    loading ||
    sizeFieldsRes.status === "error" ||
    !!sizeFieldsRes.refreshError ||
    payload?.source === "unavailable" ||
    (!Array.isArray(fields) && !(emptyListRecorded && fields === undefined));

  const rawFields = useMemo(() => {
    if (unavailable || !Array.isArray(fields)) return [];
    return fields.map((item, index) => {
      const r = asRecord(item) ?? {};
      const params = r.params;
      const summary = sizeFieldParamSummary(params);
      const source =
        asString(r.source) ??
        asString(r.owner_object_id) ??
        asString(r.owner) ??
        "shared-domain";
      const objectMatch = source.match(/^(?:object|object_mesh):(.+)$/);
      return {
        ruleId: asString(r.rule_id),
        ruleName: asString(r.rule_name),
        hitId: asString(r.hit_id),
        id: asString(r.id) ?? `${asString(r.kind) ?? "field"}-${source}-${index}`,
        kind: asString(r.kind) ?? "SizeField",
        objectId: objectMatch?.[1] ?? asString(r.owner_object_id) ?? null,
        paramSummary: summary ?? "—",
        reason: asString(r.reason),
        source,
        status: sizeFieldStatus(r),
      };
    });
  }, [fields, unavailable]);

  const applied = rawFields.filter((field) => field.status === "Applied").length;
  const rejected = rawFields.some((field) => field.status === "Rejected");
  const emptyTitle = stale
    ? "Size field report is out of date"
    : loading
      ? "Loading size field report"
      : unavailable
        ? "Size field report unavailable"
        : "No size fields in this build";
  const emptyDescription = stale
    ? "Waiting for the report for the current mesh revision."
    : loading
      ? "Reading the shared-domain build report."
      : unavailable
        ? sanitizeMeshDisplayText(
            sizeFieldsRes.error?.message ?? sizeFieldsRes.refreshError?.message ?? payload?.reason,
            "This mesh has no recorded size field data.",
          )
        : "The generator reported an empty list of size fields.";

  const thinFilmDiagnostics = useMemo(() => {
    const buildRevision = activeBuild.data?.published_resources?.mesh_revision;
    if (stale || (buildRevision != null && buildRevision !== report?.revision)) return [];
    return activeBuild.data?.shared_domain_build_report?.thin_film_diagnostics ?? [];
  }, [activeBuild.data, report?.revision, stale]);

  const sourceOptions = useMemo(() => {
    const sources = Array.from(new Set(rawFields.map((f) => f.source)));
    return [
      { label: "All sources", value: "all" },
      ...sources.map((src) => ({ label: src, value: src })),
    ];
  }, [rawFields]);

  const baseline = useMemo<SizeFieldsDraft>(() => ({ sourceFilter: "all" }), []);

  const spec = useMemo<InspectorSpec<SizeFieldsDraft>>(
    () => ({
      id: "mesh.size-fields",
      header: {
        breadcrumbs: [
          {
            id: "mesh",
            label: "Mesh",
            selection: {
              kind: "mesh.root",
              label: "Mesh",
              nodeId: "model:mesh",
              objectId: null,
              ref: null,
            },
          },
          { id: "size-fields", label: "Size Fields" },
        ],
      },
      identity: {
        domain: "mesh",
        entityId: "model:mesh:size-fields",
        icon: Ruler,
        kindLabel: "Realized Gmsh size fields & thin-film diagnostics",
        statePill: () =>
          rawFields.length > 0
            ? {
                label: `${applied} of ${rawFields.length} applied`,
                tone: rejected ? "err" : applied === rawFields.length ? "ok" : "warn",
              }
            : {
                label: stale ? "Out of date" : loading ? "Loading" : unavailable ? "No report" : "0 fields",
                tone: unavailable && !loading ? "warn" : "neutral",
              },
        title: () => "Realized Size Fields",
      },
      facts: () => [
        { id: "count", label: "Reported fields", value: unavailable ? "—" : String(rawFields.length) },
        {
          id: "sources",
          label: "Distinct sources",
          value: unavailable ? "—" : String(sourceOptions.length - 1),
        },
        {
          id: "thin-film",
          label: "Thin-film checks",
          value: String(thinFilmDiagnostics.length),
        },
      ],
      sections: [
        {
          id: "local-measurements",
          title: "Local measurements",
          icon: Ruler,
          defaultOpen: true,
          showWhen: () => rawFields.some((f) => !!f.ruleId),
          rows: [{
            type: "custom",
            wide: true,
            render: () => (
              <LocalMeasurementView
                fields={fields}
                generationId={report?.mesh_generation_id}
                inputSha256={report?.input_sha256}
              />
            ),
          }],
        },
        {
          defaultOpen: true,
          emptyState: () =>
            rawFields.length === 0
              ? {
                  description: emptyDescription,
                  icon: Ruler,
                  title: emptyTitle,
                }
              : null,
          icon: Ruler,
          id: "fields-table",
          rows: [
            {
              key: "sourceFilter",
              label: "Filter by source",
              options: sourceOptions,
              showWhen: () => rawFields.length > 0,
              type: "select",
            },
            {
              render: (ctx) => {
                const visibleFields =
                  ctx.draft.sourceFilter === "all"
                    ? rawFields
                    : rawFields.filter((f) => f.source === ctx.draft.sourceFilter);
                if (visibleFields.length === 0) {
                  return (
                    <p className="text-xs text-[var(--fm-text-muted)]">
                      No realized size fields match this source filter.
                    </p>
                  );
                }
                return (
                  <div className="fm-inspector-table" data-slot="realized-size-fields-table">
                    <div
                      aria-label="Realized size fields"
                      className="fm-inspector-table__wrap"
                      role="region"
                      tabIndex={0}
                    >
                      <table className="fm-inspector-table__el fm-inspector-table__el--stackable">
                        <thead>
                          <tr>
                            <th scope="col">Kind &amp; source</th>
                            <th scope="col">Status</th>
                            <th data-align="right" scope="col">
                              Parameters
                            </th>
                          </tr>
                        </thead>
                        <tbody>
                          {visibleFields.map((field) => {
                            const statusLower = field.status.toLowerCase();
                            const badgeVariant =
                              statusLower.includes("fail") || statusLower.includes("err")
                                ? "danger"
                                : statusLower.includes("warn") || statusLower.includes("skip")
                                  ? "warning"
                                  : "success";
                            const objectId = field.objectId;
                            return (
                              <tr
                                key={field.id}
                                data-clickable={objectId ? "true" : undefined}
                                onClick={
                                  objectId
                                    ? () =>
                                        ctx.selectNode({
                                          kind: "object.mesh",
                                          label: "Mesh",
                                          nodeId: `model:object:${objectId}:mesh`,
                                          objectId,
                                          ref: null,
                                        })
                                    : undefined
                                }
                              >
                                <th scope="row">
                                  <div className="flex flex-wrap items-center justify-between gap-2">
                                    <div className="min-w-0">
                                      <div className="break-words font-medium text-[var(--fm-text)]">
                                        {[field.ruleName ?? field.ruleId, field.hitId, field.kind, field.source].filter(Boolean).join(" · ")}
                                      </div>
                                    </div>
                                    {objectId ? (
                                      <Button
                                        size="sm"
                                        type="button"
                                        variant="ghost"
                                        onClick={(event) => {
                                          event.stopPropagation();
                                          ctx.selectNode({
                                            kind: "object.mesh",
                                            label: "Mesh",
                                            nodeId: `model:object:${objectId}:mesh`,
                                            objectId,
                                            ref: null,
                                          });
                                        }}
                                      >
                                        Edit policy
                                      </Button>
                                    ) : null}
                                  </div>
                                </th>
                                <td>
                                  <Badge variant={badgeVariant}>{field.status}</Badge>{field.reason ? <span> · {field.reason}</span> : null}
                                </td>
                                <td
                                  className="break-words font-mono text-xs text-[var(--fm-text-secondary)]"
                                  data-align="right"
                                >
                                  {field.paramSummary}
                                </td>
                              </tr>
                            );
                          })}
                        </tbody>
                      </table>
                    </div>
                  </div>
                );
              },
              showWhen: () => rawFields.length > 0,
              type: "custom",
              wide: true,
            },
          ],
          title: "Realized size fields",
        },
        {
          defaultOpen: true,
          icon: Layers,
          id: "thin-film-diagnostics",
          rows: [
            {
              render: () => (
                <ThinFilmDiagnosticsSpecView diagnostics={thinFilmDiagnostics} />
              ),
              type: "custom",
              wide: true,
            },
          ],
          title: "Thin-film diagnostics",
        },
      ],
      commitBar: {
        mode: "readOnly",
        statusMessage: () => "Click an object-scoped row to edit its source mesh policy",
      },
    }),
    [
      applied, emptyDescription, emptyTitle, fields, loading, rawFields, rejected,
      report?.mesh_generation_id, report?.input_sha256,
      sourceOptions, stale, thinFilmDiagnostics, unavailable,
    ],
  );

  return <SpecInspectorHost baseline={baseline} selection={selection} spec={spec} />;
}
