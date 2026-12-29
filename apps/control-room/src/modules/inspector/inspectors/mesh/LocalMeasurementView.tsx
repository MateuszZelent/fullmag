"use client";

import { useEffect, useMemo, useState } from "react";

import { useKernel } from "@/kernel/KernelContext";
import type { MeshVector } from "@/shared/domain/mesh/localRules";
import { useMeshBuildHistoryResource } from "@/kernel/resources/geometryLifecycleResources";
import {
  compareLocalHit, currentMeasurementLevel, localMeasurementHistory, localMeasurementReport,
  type LocalField, type MeasurementLevel,
} from "@/shared/domain/mesh/localMeasurements";
import { downloadBlob } from "@/shared/export-3d/plot3dExportHelpers";
import { Button } from "@/shared/ui/Button";
import { Input } from "@/shared/ui/Input";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/shared/ui/Select";

function number(n: unknown, length = false) {
  if (typeof n !== "number" || !Number.isFinite(n)) return "—";
  return String(Number((n * (length ? 1e9 : 1)).toPrecision(5))) + (length ? " nm" : "");
}

function measured(field?: LocalField) {
  const m = field?.measurement;
  return m?.metric === "tet4_longest_edge" && m.status === "measured" ? m : null;
}

function coordinates(v: unknown): v is MeshVector {
  return Array.isArray(v) && v.length === 3 && v.every(Number.isFinite);
}

function Comparison({ field, before, generationId }: {
  field: LocalField; before?: MeasurementLevel; generationId: string;
}) {
  const { bus } = useKernel();
  useEffect(() => () => bus.emit("mesh:local-weak-group", null),
    [bus, generationId, field.owner_object_id, field.rule_id, field.hit_id]);
  const { previous, p95DeltaM } = compareLocalHit(field, before);
  const c = field.coverage;
  const now = measured(field);
  const prior = measured(previous);
  const rows = [
    ["Elements", number(prior?.count), number(now?.count)],
    ["Magnetic", number(prior?.magnetic_count), number(now?.magnetic_count)],
    ["Air", number(prior?.air_count), number(now?.air_count)],
    ["Median edge", number(prior?.median_m, true), number(now?.median_m, true)],
    ["P95 edge", number(prior?.p95_m, true), number(now?.p95_m, true)],
    ["Longest edge", number(prior?.max_m, true), number(now?.max_m, true)],
    ["Min mean ratio", number(prior?.min_mean_ratio), number(now?.min_mean_ratio)],
    ["Weak cells", number(prior?.weak_count), number(now?.weak_count)],
    ["Invalid", number(prior?.invalid_count), number(now?.invalid_count)],
  ];
  return (
    <div className="space-y-2 break-words text-xs tabular-nums">
      <p className="font-medium">{field.rule_name ?? field.rule_id} · {field.hit_id ?? "No hit ID"}</p>
      <p>{field.owner_object_id ?? "No owner ID"} · {field.rule_id}</p>
      {typeof field.pair_components === "number" && <p>
        {field.pair_components} connected {field.pair_components === 1 ? "patch" : "patches"} ·{" "}
        {field.pair_component_basis === "shared_triangles" ? "shared triangles"
          : field.pair_component_basis === "gap_tet4_centroids" ? "gap Tet4 centroids" : "unknown basis"}
      </p>}
      {c ? <p>
        {c.complete ? "Complete coverage" : "Incomplete coverage"} · {c.expected} expected · {c.found} found ·{" "}
        {c.excluded} excluded · {c.applied} applied · {c.measured} measured · {c.unmeasured} unmeasured
      </p> : <p>Coverage unavailable</p>}
      {!now && <p>Current measurement · {field.measurement?.status ?? "unavailable"} ·{" "}
        {field.measurement?.reason ?? field.reason ?? "No comparable Tet4 edge data"}</p>}
      {before && !prior && <p>No unique measured match in the earlier generation.</p>}
      {(now || prior) && <>
        <table className="w-full text-right">
          <caption className="text-left text-fm-muted">Longest edge per Tet4 element</caption>
          <thead><tr><th className="text-left">Metric</th><th>Before</th><th>Current</th></tr></thead>
          <tbody>{rows.map(([label, old, current]) => (
            <tr key={label}>
              <th scope="row" className="text-left font-normal">{label}</th>
              <td>{old}</td><td>{current}</td>
            </tr>
          ))}</tbody>
        </table>
        {now && prior && p95DeltaM === null && <p>Target, measurement basis or P95 changed or is unavailable. No delta calculated.</p>}
        {p95DeltaM !== null && <p>P95 change · {number(p95DeltaM, true)}</p>}
      </>}
      {now?.weak_groups?.map((group, i) => <div key={i}>
        <p>Weak group {i + 1} · {group.count} elements · Min mean ratio {number(group.min_mean_ratio)}</p>
        <p>Center · {group.center_m.map((v) => number(v, true)).join(" / ")}</p>
        <p>Extent · {group.size_m.map((v) => number(v, true)).join(" / ")}</p>
        {field.owner_object_id && <Button size="sm" type="button" onClick={() => {
          if (!field.owner_object_id || !coordinates(group.center_m) || !coordinates(group.size_m)) return;
          bus.emit("mesh:local-weak-group", {
            generationId, objectId: field.owner_object_id, center: group.center_m, size: group.size_m,
          });
        }}>Show group {i + 1} in 3D</Button>}
      </div>)}
      {!!now?.weak_groups?.length && <Button type="button" size="sm"
        onClick={() => bus.emit("mesh:local-weak-group", null)}>Clear highlight</Button>}
      {now?.weak_groups_truncated && <p>Only a subset of weak groups is shown.</p>}
    </div>
  );
}

export function LocalMeasurementView({ generationId, inputSha256, fields }: {
  generationId?: string | null;
  inputSha256?: string | null;
  fields: unknown;
}) {
  const current = useMemo(() => currentMeasurementLevel(generationId, inputSha256, fields),
    [fields, generationId, inputSha256]);
  const history = useMeshBuildHistoryResource({ enabled: !!current });
  const levels = useMemo(() => current && history.status === "ready" && !history.refreshError
    ? localMeasurementHistory(history.data?.history, current.generationId) : [],
  [current, history.data, history.status, history.refreshError]);
  const [chosen, setChosen] = useState<string | null>(null);
  const [query, setQuery] = useState("");
  const [index, setIndex] = useState(0);
  const [exportError, setExportError] = useState(false);
  const matches = useMemo(() => {
    const term = query.trim().toLowerCase();
    return (current?.fields ?? []).filter((f) =>
      !term || [f.rule_name, f.rule_id, f.owner_object_id, f.hit_id, f.measurement?.status].some((v) =>
        typeof v === "string" && v.toLowerCase().includes(term)));
  }, [current, query]);
  if (!current) return <p>Mesh generation unavailable. Local comparison is disabled.</p>;
  const before = chosen ? levels.find((level) => level.generationId === chosen) : levels[0];
  const selected = Math.max(0, Math.min(index, matches.length - 1));
  const field = matches[selected];
  return (
    <div className="min-w-0 space-y-2 break-words" data-slot="local-mesh-measurements">
      <p>Current · {current.generationId}</p>
      {levels.length > 0 ? <>
        <Select value={before?.generationId ?? ""} onValueChange={setChosen}>
          <SelectTrigger aria-label="Previous mesh generation"><SelectValue placeholder="Choose generation" /></SelectTrigger>
          <SelectContent>{levels.map((level) => (
            <SelectItem key={level.generationId} value={level.generationId}>{level.generationId}</SelectItem>
          ))}</SelectContent>
        </Select>
        {!before && <p>The selected generation is no longer available.</p>}
      </> : <p>{history.status === "loading" ? "Loading build history…" : "No earlier local measurements available."}</p>}
      <Input aria-label="Filter local measurements" value={query} placeholder="Rule, owner, hit or status"
        onChange={(event) => { setQuery(event.target.value); setIndex(0); }} />
      <div className="flex items-center justify-between gap-1">
        <Button type="button" size="sm" disabled={selected === 0} onClick={() => setIndex(selected - 1)}>Previous</Button>
        <span role="status">{field ? selected + 1 : 0} of {matches.length}</span>
        <Button type="button" size="sm" disabled={selected + 1 >= matches.length} onClick={() => setIndex(selected + 1)}>Next</Button>
      </div>
      {field ? <Comparison field={field} before={before} generationId={current.generationId} /> : <p>No matching local measurements.</p>}
      <p className="text-xs text-fm-muted">
        Matching IDs identify selections. Geometry and sizing may differ between builds.
        Export includes all local rules in the displayed generations.
      </p>
      <Button type="button" size="sm" onClick={() => {
        try {
          const json = JSON.stringify(localMeasurementReport(current, before), null, 2);
          downloadBlob(new Blob([json], { type: "application/json" }), "local-mesh-measurements.json");
          setExportError(false);
        } catch {
          setExportError(true);
        }
      }}>Export measurements</Button>
      {exportError && <p role="status">Could not download the local measurement report.</p>}
    </div>
  );
}
