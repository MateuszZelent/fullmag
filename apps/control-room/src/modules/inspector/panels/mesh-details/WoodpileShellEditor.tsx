"use client";

import { ArrowDown, ArrowUp, Trash2 } from "lucide-react";
import { useEffect, useMemo, useState } from "react";

import { useMeshBuildCurrent, useMeshSharedDomainReportResource } from "@/kernel/resources/geometryLifecycleResources";
import { meshPipelineStatusIsActive, normalizeMeshPipelineStatus, resolveMeshBuildStatusLabel } from "@/shared/domain/mesh/buildPipeline";
import { useKernel } from "@/kernel/KernelContext";
import type { SceneGeometryBoundsMeters } from "@/shared/domain/geometry/sceneGeometryBounds";
import type { MeshVector } from "@/shared/domain/mesh/localRules";
import {
  readShellPolicyText, readShellRecipe, shellExtent, shellPolicyError, shellSizingError, shellZones,
  type ShellProfile, type ShellRecipe, type ShellRegion,
} from "@/shared/domain/mesh/woodpileShell";
import { Button } from "@/shared/ui/Button";

import { asRecord } from "../MeshResourceView";
import { Scalar, Vector } from "./LocalRuleInputs";

type Publication = {
  binding: "current" | "stale" | "unreported";
  session: string | null;
  sceneRevision: number | null;
  meshRevision?: number | null;
  generation?: string | null;
  saved: boolean;
};

type Props = {
  objectId: string;
  configText: string;
  geometry: unknown;
  publication: Publication;
  custom: boolean;
  disabled: boolean;
  onChange: (text: string) => void;
  onIncompatibleRequest?: () => void;
};

function startingProfile(extent: MeshVector, minimum: number, maximum: number): ShellProfile {
  return {
    cap_start: Math.max(extent[0], extent[1]) * 0.9,
    cap_maximum_element_size: Math.max(minimum, maximum * 0.75),
    transition_distance: maximum,
    grading_half_size: extent,
    interface_tolerance: 0,
  };
}

function ProfileFields({ profile, change }: {
  profile: ShellProfile; change: (patch: Partial<ShellProfile>) => void;
}) {
  return <>
    <div className="grid grid-cols-2 gap-2">
      <Scalar label="Cap start" value={profile.cap_start} update={v => change({ cap_start: v })} />
      <Scalar label="Cap maximum" value={profile.cap_maximum_element_size} update={v => change({ cap_maximum_element_size: v })} />
      <Scalar label="Transition" value={profile.transition_distance} update={v => change({ transition_distance: v })} />
      <Scalar label="Interface tolerance" value={profile.interface_tolerance} update={v => change({ interface_tolerance: v })} />
    </div>
    <Vector label="Air grading half-size" value={profile.grading_half_size} update={v => change({ grading_half_size: v })} />
    <p className="text-fm-muted">The cap maximum applies where max(|x|, |y|) reaches Cap start. Transition extends inward. Air grading starts outside the box centered at the origin.</p>
  </>;
}

function RegionFields({ region, profile, change }: {
  region: ShellRegion; profile: ShellProfile; change: (patch: Partial<ShellRegion>) => void;
}) {
  const { bounds, priority_ramp: ramp } = region;
  return <>
    <div className="grid grid-cols-2 gap-2">
      <Scalar label="Edge splits" length={false} value={region.splits} update={v => change({ splits: v })} />
      {!bounds && <Scalar label="Outside XY" value={region.outside_xy} update={v => change({ outside_xy: v })} />}
    </div>
    {bounds ? <>
      <Vector label="Lower corner" value={bounds[0]} update={v => change({ bounds: [v, bounds[1]] })} />
      <Vector label="Upper corner" value={bounds[1]} update={v => change({ bounds: [bounds[0], v] })} />
    </> : <p className="text-fm-muted">Select material edge midpoints with max(|x|, |y|) &gt; Outside XY.</p>}
    <Button size="sm" type="button" aria-pressed={!!ramp} onClick={() => change({
      priority_ramp: ramp ? undefined : [profile.cap_start, profile.cap_start + profile.transition_distance],
    })}>{ramp ? "Remove priority ramp" : "Add priority ramp"}</Button>
    {ramp && <>
      <div className="grid grid-cols-2 gap-2">
        <Scalar label="Ramp start" value={ramp[0]} update={v => change({ priority_ramp: [v as number, ramp[1]] })} />
        <Scalar label="Ramp end" value={ramp[1]} update={v => change({ priority_ramp: [ramp[0], v as number] })} />
      </div>
      <p className="text-fm-muted">Raise edge priority by up to 25% as max(|x|, |y|) increases from start to end.</p>
    </>}
  </>;
}

export function WoodpileShellEditor({ objectId, configText, geometry, custom, disabled, publication, onChange, onIncompatibleRequest }: Props) {
  const config = useMemo(() => readShellPolicyText(configText), [configText]);
  const extent = useMemo(() => shellExtent(geometry), [geometry]);
  const recipe = useMemo(() => readShellRecipe(config?.operations), [config]);
  useEffect(() => {
    if (recipe !== null) onIncompatibleRequest?.();
  }, [recipe, onIncompatibleRequest]);
  if (!config) return null;
  if (typeof recipe === "string") return <p role="alert">{recipe} Check the advanced mesh JSON.</p>;
  if (!recipe) return extent && <AddShell config={config} extent={extent} disabled={disabled} onChange={onChange} />;
  return <ShellFields objectId={objectId} publication={publication} extent={extent} recipe={recipe} disabled={disabled || !custom}
    issue={shellPolicyError(config)} commit={next => {
      const updated = { ...config };
      if (next) updated.operations = [
        { kind: "woodpile_shell", params: next.profile },
        ...next.regions.map(params => ({ kind: "refine_region", params })),
      ];
      else delete updated.operations;
      onChange(JSON.stringify(updated, null, 2));
    }} />;
}

function AddShell({ config, extent, disabled, onChange }: {
  config: Record<string, unknown>; extent: SceneGeometryBoundsMeters; disabled: boolean; onChange: Props["onChange"];
}) {
  const reach = (i: number) => Math.max(Math.abs(extent.min[i]), Math.abs(extent.max[i]));
  const half: MeshVector = [reach(0), reach(1), reach(2)];
  // Propose initial lengths only for missing values. Applying still requires explicit confirmation.
  const options: Record<string, unknown> = { ...config };
  const hmax = config.maximum_element_size ?? config.hmax;
  const hmin = config.minimum_element_size ?? config.hmin;
  if (hmax == null || hmax === "") {
    options.maximum_element_size = String(Math.max(...half) / 16);
  }
  const maximum = Number(options.maximum_element_size ?? hmax);
  if (hmin == null || hmin === "") options.minimum_element_size = String(maximum / 5);
  const minimum = Number(options.minimum_element_size ?? hmin);
  const unavailable = config.operations != null && (!Array.isArray(config.operations) || config.operations.length)
    ? "Review the existing mesh operations before adding a shell."
    : shellSizingError(options);
  return <div className="mb-2 space-y-1 text-xs">
    <Button type="button" size="sm" disabled={disabled || !!unavailable} onClick={() => {
      const profile = startingProfile(half, minimum, maximum);
      onChange(JSON.stringify({ ...options, mode: "custom", operations: [{ kind: "woodpile_shell", params: profile }] }, null, 2));
    }}>Add woodpile shell</Button>
    {!unavailable && (!hmin || !hmax) && <p>Proposed body sizes · {Number((minimum * 1e9).toPrecision(5))} to {Number((maximum * 1e9).toPrecision(5))} nm. Review before Apply.</p>}
    <p className="text-fm-muted">{unavailable ?? "Use quadratic geometry, one coated stack and a manual Airbox. Apply, then Build All."}</p>
  </div>;
}

function matchingOperations(report: ReturnType<typeof asRecord>, objectId: string, recipe: ShellRecipe) {
  const rows = Array.isArray(report?.operation_statuses) ? report.operation_statuses.map(asRecord).filter(row =>
    row?.scope === objectId && (row.kind === "woodpile_shell" || row.kind === "refine_region")) : [];
  if (rows.length !== recipe.regions.length + 1 || rows.some((row, i) => row?.status !== "applied" ||
        row.kind !== (i ? "refine_region" : "woodpile_shell") ||
        (i > 0 && asRecord(row.details)?.splits !== recipe.regions[i - 1].splits))) return [];
  return rows;
}

function ShellBuildResult({ publication, objectId, index, recipe }: {
  publication: Publication; objectId: string; index: number; recipe: ShellRecipe;
}) {
  const { saved, sceneRevision, meshRevision, generation } = publication;
  const build = useMeshBuildCurrent({ enabled: saved });
  const running = build.status === "ready" && !build.refreshError && meshPipelineStatusIsActive(
    resolveMeshBuildStatusLabel(build.data?.active_build ?? null,
      normalizeMeshPipelineStatus(build.data?.mesh_pipeline_status).filter(step => step.id.toLowerCase() !== "ready")),
  );
  const resource = useMeshSharedDomainReportResource({ enabled: saved && !!generation && !running });
  if (!saved) return <p>Draft · Apply and rebuild to verify the changes.</p>;
  if (running) return <p role="status">Mesh build in progress. Follow Mesh Jobs for details.</p>;
  const report = asRecord(resource.data?.report);
  const summary = asRecord(report?.last_build_summary);
  const source = summary?.source_scene_revision ?? asRecord(summary?.geometry_realization)?.source_scene_revision ??
    report?.source_scene_revision;
  const details = asRecord(matchingOperations(report, objectId, recipe)[index]?.details);
  if (resource.status !== "ready" || resource.refreshError || !generation || generation !== report?.mesh_generation_id ||
      meshRevision == null || meshRevision !== resource.data?.revision || sceneRevision == null ||
      publication.binding === "stale" || (sceneRevision !== source && publication.binding !== "current") ||
      typeof details?.cells_after !== "number") {
    return <p>Current shell report unavailable. Use Build All after applying.</p>;
  }
  return <div className="space-y-1" role="status">
    <p>Build · {details.cells_after.toLocaleString("en-US")} domain cells after {index ? "region " + index : "cap sizing"}</p>
    {typeof details.splits === "number" && typeof details.rejected === "number" &&
      <p>{details.splits.toLocaleString("en-US")} splits · {details.rejected.toLocaleString("en-US")} rejected candidates</p>}
    {typeof details.min_relative_det_j === "number" &&
      <p>Relative det J lower bound · {details.min_relative_det_j.toPrecision(5)}</p>}
    {typeof details.correction_max_m === "number" &&
      <p>Max interface correction · {Number((details.correction_max_m * 1e9).toPrecision(5))} nm</p>}
  </div>;
}

function ShellFields({ recipe, extent, issue, objectId, disabled, publication, commit }: {
  publication: Publication;
  recipe: ShellRecipe; extent: SceneGeometryBoundsMeters | null; issue: string | null;
  objectId: string; disabled: boolean; commit: (next: ShellRecipe | null) => void;
}) {
  const { bus } = useKernel();
  const { profile, regions } = recipe;
  const [selected, select] = useState(0);
  const index = selected <= regions.length ? selected : 0;
  const current = regions[index - 1];
  const preview = useMemo(() => extent && !issue && !disabled ? shellZones(recipe, extent, index) : null,
    [recipe, extent, index, issue, disabled]);
  const { session } = publication;
  useEffect(() => {
    if (!session) return;
    const publish = () => bus.emit("mesh:local-rule-preview", {
      session, objectId, rule: null, shellZones: preview ?? undefined,
    });
    const off = bus.on("mesh:local-rule-preview-requested", event => {
      if (event.session === session) publish();
    });
    publish();
    return () => {
      off();
      bus.emit("mesh:local-rule-preview", { session, objectId, rule: null });
    };
  }, [bus, session, objectId, preview]);

  function update(next: ShellRegion[], position: number) {
    select(position);
    commit({ profile, regions: next });
  }
  function move(from: number, to: number) {
    const ordered = [...regions];
    ordered.splice(to, 0, ...ordered.splice(from, 1));
    update(ordered, to + 1);
  }
  function append(box: boolean) {
    const [x, y, z] = profile.grading_half_size;
    const pass: ShellRegion = box
      ? { splits: 1, bounds: extent ? [[...extent.min], [...extent.max]] : [[-x, -y, -z], [x, y, z]] }
      : { splits: 1, outside_xy: profile.cap_start };
    update([...regions, pass], regions.length + 1);
  }

  return <fieldset disabled={disabled} className="min-w-0 space-y-2 break-words text-xs tabular-nums" data-slot="woodpile-shell">
    <legend className="font-medium">Woodpile shell · quadratic geometry</legend>
    <p>{regions.length} regions · {regions.reduce((sum, r) => sum + r.splits, 0).toLocaleString("en-US")} requested edge splits</p>
    <Button type="button" size="sm" className="w-full justify-between" aria-pressed={!index}
      variant={index ? "ghost" : "secondary"} onClick={() => select(0)}>
      Cap sizing <span>{Number((profile.cap_maximum_element_size * 1e9).toPrecision(6))} nm</span>
    </Button>
    <ol aria-label="Refinement order" className="max-h-44 overflow-y-auto">
      {regions.map((r, i) => {
        const id = "region " + (i + 1);
        return <li key={id} className="flex items-center gap-1">
          <Button type="button" size="sm" variant={i === index - 1 ? "secondary" : "ghost"}
            className="min-w-0 flex-1 justify-between" aria-pressed={i === index - 1}
            aria-label={"Preview " + id} onClick={() => select(i + 1)}>
            <span className="truncate">{i + 1}. {r.bounds ? "Box" : "Caps"}</span>
            <span>{r.splits.toLocaleString("en-US")}</span>
          </Button>
          <Button type="button" size="icon" aria-label={"Move " + id + " up"} disabled={!i}
            onClick={() => move(i, i - 1)}><ArrowUp size={14} /></Button>
          <Button type="button" size="icon" aria-label={"Move " + id + " down"} disabled={i === regions.length - 1}
            onClick={() => move(i, i + 1)}><ArrowDown size={14} /></Button>
          <Button type="button" size="icon" aria-label={"Remove " + id}
            onClick={() => update(regions.filter((_, n) => n !== i), 0)}><Trash2 size={14} /></Button>
        </li>;
      })}
    </ol>
    <div className="flex flex-wrap gap-1">
      <Button type="button" size="sm" onClick={() => append(false)}>Add cap region</Button>
      <Button type="button" size="sm" onClick={() => append(true)}>Add box region</Button>
    </div>
    <ShellBuildResult publication={publication} objectId={objectId} recipe={recipe} index={index} />
    {issue && <p role="alert" className="text-fm-danger">{issue}</p>}
    {!extent && <p role="alert">Preview unavailable. Check the Difference of two single-layer Woodpile stacks.</p>}
    {preview && !preview.boxes.length && <p role="alert">The selected area is outside the stack.</p>}
    {current ? <RegionFields region={current} profile={profile} change={patch =>
      update(regions.map((r, i) => i === index - 1 ? { ...r, ...patch } : r), index)} /> :
      <ProfileFields profile={profile} change={patch => commit({ profile: { ...profile, ...patch }, regions })} />}
    <p className="text-fm-muted">World coordinates. Use a manual box with linear air grading and growth above 1. Apply, then Build All to verify and run the passes in order.</p>
    <Button size="sm" type="button" variant="ghost" onClick={() => commit(null)}>
      <Trash2 size={14} />Remove shell and regions
    </Button>
  </fieldset>;
}
