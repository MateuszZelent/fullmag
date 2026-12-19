"use client";

import { useMeshSharedDomainReportResource } from "@/kernel/resources/geometryLifecycleResources";
import { asRecord, type JsonRecord } from "../MeshResourceView";

function lengths(value: unknown): number[] | null {
  const values = Array.isArray(value) ? value : [value, value, value];
  return values.length === 3 && values.every((v) => typeof v === "number" && Number.isFinite(v) && v > 0)
    ? values : null;
}

function scaleOf(params: JsonRecord | null): number[] | null {
  const units: Record<string, number> = {
    m: 1, cm: 1e-2, mm: 1e-3, um: 1e-6, "µm": 1e-6, "μm": 1e-6, nm: 1e-9, pm: 1e-12,
  };
  const multiplier = units[String(params?.units ?? "m").trim().toLowerCase()];
  const raw = lengths(params?.scale === undefined ? 1 : params.scale);
  return raw && multiplier ? lengths(raw.map((v) => v * multiplier)) : null;
}

function nm(value: number): number {
  return Number((value * 1e9).toPrecision(6));
}

function matchingDetails(data: unknown, objectId: string, revision: number | null | undefined) {
  const report = asRecord(asRecord(data)?.report);
  const source = report?.source_scene_revision ?? asRecord(report?.last_build_summary)?.source_scene_revision;
  if (revision == null || source !== revision || !Array.isArray(report?.operation_statuses)) return null;
  const entry = report.operation_statuses.map(asRecord).find((op) =>
    op?.kind === "stl_shells" && op.scope === objectId && op.status === "applied");
  return asRecord(entry?.details);
}

export function ImportedStlSummary({ geometry, objectId, sceneRevision }: {
  geometry: JsonRecord | null;
  objectId: string;
  sceneRevision: number | null | undefined;
}) {
  const params = asRecord(geometry?.geometry_params);
  const isStl = String(params?.format).toLowerCase() === "stl" || /\.stl$/i.test(String(params?.source));
  const resource = useMeshSharedDomainReportResource({ enabled: isStl });
  if (!isStl) return null;
  const details = resource.status === "ready" ? matchingDetails(resource.data, objectId, sceneRevision) : null;
  const scale = lengths(details?.scale_m) ?? scaleOf(params);
  const extent = lengths(details?.extent_m);
  const shells = details?.shell_count;
  const cavities = details?.cavity_count;
  const volume = details?.enclosed_material_volume_m3;
  return (
    <section aria-label="Imported STL" className="mb-2 space-y-1 text-xs tabular-nums">
      <p className="font-medium">STL scale · {scale
        ? (scale.every((v) => v === scale[0]) ? nm(scale[0]) : scale.map(nm).join(" × ")) + " nm per source unit"
        : "Check the source unit and scale"}</p>
      {params?.volume === "surface" ? (
        <p>Surface preview only. Import a closed volume to build a FEM mesh.</p>
      ) : extent && typeof shells === "number" && typeof cavities === "number" ? (
        <>
          <p>{extent.map(nm).join(" × ")} nm · {shells} closed {shells === 1 ? "shell" : "shells"}
            {" · "}{cavities} {cavities === 1 ? "cavity" : "cavities"}</p>
          {typeof volume === "number" && (
            <p>Enclosed material · {Number((volume * 1e27).toPrecision(6))} nm³</p>
          )}
          {shells === 1 && <p>One closed boundary defines a solid. Coating thickness is unknown.</p>}
        </>
      ) : <p>Build to check shell closure and nesting.</p>}
      <p className="text-fm-muted">
        STL has no CAD history. Use a manual box, sphere or point. Refinement cannot restore missing surface detail.
      </p>
    </section>
  );
}
