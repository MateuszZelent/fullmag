"use client";

import { useEffect, useMemo, useState } from "react";
import { useKernel } from "@/kernel/KernelContext";
import { publishCadPreview } from "@/kernel/events/cadPreview";
import { useCadEntityCatalog, useMeshSharedDomainRealizedSizeFieldsResource } from "@/kernel/resources/geometryLifecycleResources";
import {
  cadLevels, cadModes, cadRamp, cadSelection, defaultCadTarget, pickCadEntity, validateCadTarget,
  type CadAction, type CadCatalog, type CadLevel, type CadMode, type CadTarget,
} from "@/shared/domain/mesh/cadSelection";
import type { LocalMeshRule } from "@/shared/domain/mesh/localRules";
import { Button } from "@/shared/ui/Button";
import { Input } from "@/shared/ui/Input";
import { ChoiceField, Scalar } from "./LocalRuleInputs";

type Props = {
  objectId: string;
  ownerName: string;
  rule: LocalMeshRule;
  saved?: LocalMeshRule;
  generation?: string | null;
  background: number | null;
  active: boolean;
  sceneRevision: number | null;
  catalogRef: { current: CadCatalog | null | undefined };
  patch: (t: CadTarget) => void;
};

function sameCadTarget(a: LocalMeshRule["target"], b: LocalMeshRule["target"]) {
  const keys = Object.keys(defaultCadTarget(1)).sort();
  return JSON.stringify(a, keys) === JSON.stringify(b, keys);
}

function nm(value: unknown): string | null {
  return typeof value === "number" && Number.isFinite(value)
    ? Number((value * 1e9).toPrecision(5)) + " nm" : null;
}

function CadBuildReport({ rule, saved, generation, objectId }: Pick<Props, "rule" | "saved" | "generation" | "objectId">) {
  const savedMatches = !!saved && saved.enabled === rule.enabled && saved.hmax === rule.hmax &&
    saved.transition === rule.transition && sameCadTarget(saved.target, rule.target);
  const report = useMeshSharedDomainRealizedSizeFieldsResource({ enabled: !!generation && savedMatches });
  const result = report.data?.realized_size_fields;
  const rows = result?.fields?.filter(row => row.owner_object_id === objectId && row.rule_id === rule.id);
  if (!savedMatches) return <p>Draft · Apply and rebuild to verify this selection.</p>;
  if (!generation || report.status !== "ready" || report.refreshError || report.data?.mesh_generation_id !== generation ||
      result?.source === "unavailable" || !rows?.length) return <p>CAD build report unavailable for this selection.</p>;
  const applied = rows.filter(row => row.status === "applied" && row.applied !== false);
  const measured = applied.filter(row => row.measurement?.status === "measured");
  const skipped = rows.filter(row => row.status === "skipped" || row.status === "ignored");
  const rejected = rows.filter(row => row.status === "rejected");
  return <details className="break-all text-xs">
    <summary>Build · {applied.length} applied · {skipped.length} skipped · {rejected.length} rejected · {measured.length} measured</summary>
    <p>Generation {generation}</p>
    {rows[0].expected_hits != null && <p>{rows[0].expected_hits} expected · {rows[0].excluded_hits ?? "Unknown"} excluded</p>}
    <ul className="max-h-36 space-y-1 overflow-y-auto">{rows.slice(0, 50).map((row, i) => {
      const transition = nm(row.resolved_target?.effective_transition);
      const p95 = row.measurement?.status === "measured" ? nm(row.measurement.p95_m) : null;
      return <li key={i}>
        <p>{row.hit_id ?? rule.name} · {row.status} · {row.reason || row.measurement?.reason || row.measurement?.status || "No measurement"}</p>
        {transition && <span>Transition {transition}</span>}{p95 && <span> · P95 {p95}</span>}
      </li>;
    })}</ul>
    {rows.length > 50 && <p>First 50 of {rows.length}. Open Element Size for the full report.</p>}
  </details>;
}

const pageSize = 20;
/** A reference-only scene can still be inspected without manufacturing a draft. */
export function CadReferencePreview({ objectId, sceneRevision, onOpened }:
  Pick<Props, "objectId" | "sceneRevision"> & { onOpened?: () => void }) {
  useEffect(() => { onOpened?.(); }, [onOpened]);
  const { bus } = useKernel();
  const { data: catalog, session, error, refreshError } = useCadEntityCatalog(sceneRevision);
  const [level, setLevel] = useState<CadLevel>("edge");
  const [reason, setReason] = useState("");
  useEffect(() => {
    if (!catalog || !session) return;
    const ruleId = "reference-preview";
    const close = publishCadPreview(bus, session, { objectId, ruleId, catalog, action: "add", selected: new Set<string>(),
      target: { ...defaultCadTarget(1e-9), level }, ramp: null });
    const off = bus.on("mesh:cad-pick", pick => {
      if (pick.ruleId !== ruleId || pick.objectId !== objectId || pick.revision !== catalog.revision) return;
      const entity = catalog.entities.find(row => row.id === pick.entityId);
      setReason(pick.entityId + " · " + (entity?.unavailable_reason ?? "Reference geometry only."));
    });
    return () => { off(); close(); };
  }, [bus, catalog, level, objectId, session]);
  return <fieldset aria-label="CAD selection" data-slot="cad-selection" className="space-y-2">
    <legend>CAD reference geometry</legend>
    <ChoiceField label="Entity level" value={level} options={Object.entries(cadLevels)} onChange={value => {
      setLevel(value as CadLevel); setReason("");
    }} />
    <p role="status">{reason || (error || refreshError ? "CAD catalog unavailable." : !catalog ? "Loading CAD entities…" :
      "Reference only · " + catalog.entities.filter(row => row.level === level).length +
      " entities. Add an editable magnetic object to assign a mesh rule.")}</p>
  </fieldset>;
}

export function CadRuleEditor(props: Props) {
  const { objectId, ownerName, rule, background, active, sceneRevision, catalogRef, patch } = props;
  const { bus } = useKernel();
  const resource = useCadEntityCatalog(sceneRevision);
  const { data: catalog, session } = resource;
  const [action, setAction] = useState<CadAction>("add");
  const [query, setQuery] = useState("");
  const [page, setPage] = useState(0);
  const [feedback, setFeedback] = useState("");
  const t = useMemo((): CadTarget => {
    const raw = rule.target as CadTarget;
    return { ...defaultCadTarget(rule.hmax), ...raw,
      include: Array.isArray(raw.include) ? raw.include : [],
      exclude: Array.isArray(raw.exclude) ? raw.exclude : [] };
  }, [rule.target, rule.hmax]);
  const { selected, available, error, absent } = useMemo(
    () => cadSelection(catalog?.entities ?? [], t, objectId, rule.enabled), [catalog, objectId, rule.enabled, t]);
  const excluded = useMemo(() => new Set(t.exclude), [t.exclude]);
  const filtered = useMemo(() => {
    const search = query.trim().toLowerCase();
    return search ? available.filter(entity => entity.id.toLowerCase().includes(search) ||
      entity.object_ids.some(id => id.toLowerCase().includes(search))) : available;
  }, [available, query]);
  const currentPage = Math.max(0, Math.min(page, Math.ceil(filtered.length / pageSize) - 1));
  const ramp = cadRamp(t, rule.hmax, rule.transition, background);
  const invalid = validateCadTarget(t, rule.hmax, false);
  const update = (change: Partial<CadTarget>) => { setFeedback(""); patch({ ...t, ...change }); };
  const problem = resource.refreshError ?? resource.error;
  useEffect(() => {
    catalogRef.current = catalog;
    return () => { catalogRef.current = undefined; };
  }, [catalog, catalogRef]);
  useEffect(() => {
    if (!active || !catalog || !session) return;
    return publishCadPreview(bus, session, {
      objectId, ruleId: rule.id, catalog, target: t, action, selected,
      ramp: invalid ? null : ramp,
    });
  }, [action, active, bus, catalog, invalid, objectId, ramp, rule.id, selected, session, t]);
  useEffect(() => {
    const off = bus.on("mesh:cad-pick", event => {
      if (!active || !catalog || event.objectId !== objectId || event.ruleId !== rule.id ||
          event.revision !== catalog.revision) return;
      const entity = available.find(item => item.id === event.entityId);
      if (entity?.unavailable_reason) {
        setFeedback(entity.id + " · " + entity.unavailable_reason);
        return;
      }
      if (!entity || entity.ambiguous || event.ambiguous) {
        setFeedback("Ambiguous or missing CAD entity. Rotate the view, use the list or repair the geometry.");
        return;
      }
      setFeedback("");
      patch(pickCadEntity(t, entity.id, event.action));
    });
    return () => off();
  }, [active, available, bus, catalog, objectId, patch, rule.id, t]);

  return <fieldset aria-label="CAD selection" className="min-w-0 space-y-2 border-y border-fm-border py-2" data-slot="cad-selection">
    <legend className="font-medium">CAD selection</legend>
    <p className="break-words text-xs">Policy owner · {ownerName} · {objectId}</p>
    {!rule.enabled && <p>Disabled · preview only. Build will skip this rule.</p>}
    <div className="grid grid-cols-2 gap-2">
      <ChoiceField label="Entity level" value={t.level} options={Object.entries(cadLevels)} onChange={value => {
        const level = value as CadLevel;
        if (level === t.level) return;
        update({ level, mode: "manual", include: [], exclude: [],
          scope: level === "domain" && t.scope === "air" ? "both" : t.scope });
        setQuery(""); setPage(0);
      }} />
      <ChoiceField label="Selection mode" value={t.mode} options={cadModes(t.level)}
        onChange={value => update({ mode: value as CadMode })} />
      {t.mode === "sharp" && <Scalar label="Minimum angle (°)" length={false} value={t.angle_deg}
        update={angle_deg => update({ angle_deg })} />}
      <ChoiceField label="Refine in" value={t.scope}
        options={t.level === "domain" ? [["material", "Material"], ["both", "Both"]] :
          [["material", "Material"], ["air", "Air"], ["both", "Both"]]}
        onChange={value => update({ scope: value as CadTarget["scope"] })} />
      <Scalar label="Min size" value={t.hmin} update={hmin => update({ hmin })} />
      {t.level !== "domain" && <>
        <Scalar label="Thickness" value={t.thickness} update={thickness => update({ thickness })} />
        <Scalar label="Growth" value={t.growth} length={false} update={growth => update({ growth })} />
      </>}
    </div>
    <p className="text-xs text-fm-muted">{t.level === "domain" ? "Interior only · no transition outside the domain."
      : ramp == null ? "Transition depends on the background size at Build."
      : "Estimated transition to owner background · " + Number((ramp * 1e9).toPrecision(4)) + " nm"}</p>
    <div className="flex flex-wrap gap-1" role="group" aria-label="CAD pick action">
      {(["add", "exclude"] as const).map(mode => <Button key={mode} type="button" size="sm"
        aria-label={mode === "add" ? "Add to selection" : "Exclude from selection"}
        variant={action === mode ? "primary" : "secondary"} aria-pressed={action === mode}
        onClick={() => setAction(mode)}>{mode === "add" ? "Add" : "Exclude"}</Button>)}
      <Button type="button" size="sm" onClick={() => update({ include: [], exclude: [], mode: "manual" })}>Clear selection</Button>
    </div>
    <div role="status" className="break-words tabular-nums">
      {catalog ? <><strong>{selected.size} selected · {available.filter(entity => !entity.unavailable_reason && !entity.ambiguous).length} available</strong>
        <p>{t.include.length} added · {excluded.size} excluded · scene {catalog.revision}</p>
        <p>{feedback || error}</p></> : problem ?
        <p>CAD catalog unavailable. {problem instanceof Error ? problem.message : String(problem)}</p>
        : <p>{sceneRevision == null ? "CAD selection needs a current scene revision." : "Loading CAD entities…"}</p>}
    </div>
    {(!catalog || error) && <Button type="button" size="sm" onClick={() => void resource.refetch()}>Recheck selection</Button>}
    {!!absent.size && catalog && <Button size="sm" type="button" onClick={() => update({
      include: t.include.filter(id => !absent.has(id)), exclude: t.exclude.filter(id => !absent.has(id)),
    })}>Remove missing IDs ({absent.size})</Button>}
    <p className="text-xs text-fm-muted">Click in 3D or use the list. Filters keep additions and exclusions. Changing level resets them. Seams require manual selection.</p>
    {catalog && <>
      <Input aria-label="Find CAD entity" placeholder="Find by ID or object" value={query} onChange={e => {
        setQuery(e.target.value); setPage(0);
      }} />
      <ul className="max-h-40 space-y-1 overflow-y-auto" aria-label="CAD entities">
        {filtered.slice(currentPage * pageSize, (currentPage + 1) * pageSize).map(entity => {
          const id = entity.id;
          const state = entity.unavailable_reason ? "Reference" : entity.ambiguous ? "Ambiguous" : selected.has(id) ? "Selected" : excluded.has(id) ? "Excluded" : "Available";
          return <li key={id}><Button type="button" size="sm" disabled={entity.ambiguous || !!entity.unavailable_reason}
            aria-label={(action === "add" ? "Add " : "Exclude ") + id}
            aria-description={entity.unavailable_reason || state}
            title={id + " · " + entity.object_ids.join(", ") + " · " + (entity.unavailable_reason ?? state)}
            aria-pressed={action === "add" ? selected.has(id) : excluded.has(id)}
            className="w-full justify-between" onClick={() => update(pickCadEntity(t, id, action))}>
            <span className="truncate">{id}{entity.seam ? " · seam" : ""}</span>
            <span className="shrink-0">{state}</span>
          </Button></li>;
        })}
      </ul>
      {filtered.length > pageSize && <div className="flex items-center justify-between">
        <Button size="sm" type="button" disabled={!currentPage} onClick={() => setPage(currentPage - 1)}>Previous</Button>
        <span>{currentPage + 1} / {Math.ceil(filtered.length / pageSize)}</span>
        <Button size="sm" type="button" disabled={(currentPage + 1) * pageSize >= filtered.length}
          onClick={() => setPage(currentPage + 1)}>Next</Button>
      </div>}
    </>}
    <CadBuildReport {...props} />
  </fieldset>;
}
