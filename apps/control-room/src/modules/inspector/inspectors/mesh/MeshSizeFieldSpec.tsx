"use client";

import { Layers, Ruler } from "lucide-react";
import { useMemo, type ReactNode } from "react";

import * as geometryLifecycleResources from "@/kernel/resources/geometryLifecycleResources";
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
import { asRecord, asString } from "./meshShared";

export interface SizeFieldsDraft {
  sourceFilter: string;
}

export function MeshSizeFieldsInspectorSpecPanel({
  selection,
}: InspectorPanelProps): ReactNode {
  const sizeFieldsRes =
    geometryLifecycleResources.useMeshSharedDomainRealizedSizeFieldsResource();
  const activeBuild = geometryLifecycleResources.useMeshBuildCurrent();

  const rawFields = useMemo(() => {
    const rec = asRecord(sizeFieldsRes.data);
    const nested = asRecord(rec?.realized_size_fields);
    const list = Array.isArray(nested?.fields)
      ? nested.fields
      : Array.isArray(rec?.fields)
        ? rec.fields
        : Array.isArray(rec?.size_fields)
          ? rec.size_fields
          : [];
    return list.map((item, index) => {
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
        id: asString(r.id) ?? `${asString(r.kind) ?? "field"}-${source}-${index}`,
        kind: asString(r.kind) ?? "SizeField",
        objectId: objectMatch?.[1] ?? asString(r.owner_object_id) ?? null,
        paramSummary: summary ?? sanitizeMeshDisplayText(r.reason ?? source, "applied"),
        source,
        status: sanitizeMeshDisplayText(r.status, "applied"),
      };
    });
  }, [sizeFieldsRes.data]);

  const thinFilmDiagnostics = useMemo(
    () =>
      activeBuild.data?.shared_domain_build_report?.thin_film_diagnostics ?? [],
    [activeBuild.data],
  );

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
            ? { label: `${rawFields.length} active`, tone: "ok" }
            : { label: "No fields realized", tone: "neutral" },
        title: () => "Realized Size Fields",
      },
      facts: () => [
        { id: "count", label: "Realized fields", value: String(rawFields.length) },
        {
          id: "sources",
          label: "Distinct sources",
          value: String(Math.max(0, sourceOptions.length - 1)),
        },
        {
          id: "thin-film",
          label: "Thin-film checks",
          value: String(thinFilmDiagnostics.length),
        },
      ],
      sections: [
        {
          defaultOpen: true,
          emptyState: () =>
            rawFields.length === 0
              ? {
                  description:
                    "Build the shared-domain FEM mesh to materialize distance, curvature, and object size fields.",
                  icon: Ruler,
                  title: "No realized size fields yet",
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
                                        {field.kind}
                                      </div>
                                      <div className="break-words text-xs font-normal text-[var(--fm-text-muted)]">
                                        {field.source}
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
                                  <Badge variant={badgeVariant}>{field.status}</Badge>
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
    [rawFields, sourceOptions, thinFilmDiagnostics],
  );

  return <SpecInspectorHost baseline={baseline} selection={selection} spec={spec} />;
}
