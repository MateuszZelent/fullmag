"use client";

import { useId, useState } from "react";

import type { SceneResource } from "@/kernel/api/apiTypes";
import {
  defaultLocalMeshTarget, isCrossingId, localMeshTargetNames,
  type LocalMeshRule, type LocalMeshTarget, type MeshVector,
} from "@/shared/domain/mesh/localRules";
import { Button } from "@/shared/ui/Button";
import { Input } from "@/shared/ui/Input";
import { NumericDraftInput } from "@/shared/ui/NumericDraftInput";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/shared/ui/Select";
import { Switch } from "@/shared/ui/Switch";

type Choice = readonly [string, string];

export function ChoiceField({ label, value, options, onChange }: {
  label: string;
  value?: string;
  options: readonly Choice[];
  onChange: (value: string) => void;
}) {
  const id = useId();
  return (
    <div className="min-w-0 space-y-1">
      <label htmlFor={id}>{label}</label>
      <Select value={value ?? ""} onValueChange={onChange}>
        <SelectTrigger id={id} aria-label={label}><SelectValue placeholder="Choose…" /></SelectTrigger>
        <SelectContent>
          {options.map(([key, name]) => <SelectItem key={key} value={key}>{name}</SelectItem>)}
        </SelectContent>
      </Select>
    </div>
  );
}

export function Scalar({ label, value, update, length = true, optional = false }: {
  label: string;
  value?: number;
  update: (v: number | undefined) => void;
  length?: boolean;
  optional?: boolean;
}) {
  const unit = length ? 1e-9 : 1;
  return (
    <label className="block min-w-0 space-y-1">
      <span>{label}{length ? " (nm)" : ""}</span>
      <NumericDraftInput
        aria-label={label + (length ? " (nm)" : "")}
        allowEmpty={optional}
        placeholder={optional ? "Auto" : undefined}
        value={value == null ? null : Number((value / unit).toPrecision(12))}
        onCommit={(v) => update(v === null ? undefined : length ? v / 1e9 : v)}
      />
    </label>
  );
}

export function Vector({ label, value, update, length = true }: {
  label: string;
  value: MeshVector;
  update: (v: MeshVector) => void;
  length?: boolean;
}) {
  return (
    <fieldset className="min-w-0">
      <legend>{label}{length ? " (nm)" : ""}</legend>
      <div className="grid grid-cols-3 gap-1">
        {["X", "Y", "Z"].map((axis, i) => (
          <NumericDraftInput
            key={axis}
            aria-label={label + " " + axis + (length ? " (nm)" : "")}
            value={Number((value[i] / (length ? 1e-9 : 1)).toPrecision(12))}
            onCommit={(v) => {
              if (v == null) return;
              const next: MeshVector = [...value];
              next[i] = length ? v / 1e9 : v;
              update(next);
            }}
          />
        ))}
      </div>
    </fieldset>
  );
}

function CrossingExceptions({ rule, patch }: {
  rule: LocalMeshRule;
  patch: (change: Partial<LocalMeshRule>) => void;
}) {
  const [id, setId] = useState("");
  const key = id.trim();
  const valid = isCrossingId(key);
  const omit = Array.isArray(rule.exclude) ? rule.exclude.filter((v) => typeof v === "string") : [];
  const overrides = rule.overrides ?? {};
  const omitted = new Set(omit);
  const entries = [...new Set([...omitted, ...Object.keys(overrides)])];
  function change(hitId: string, value: number | "exclude" | null) {
    const next = { ...overrides };
    delete next[hitId];
    const exclude = omit.filter((item) => item !== hitId);
    if (value === "exclude") exclude.push(hitId);
    else if (value != null) next[hitId] = value;
    patch({ exclude, overrides: next });
  }
  return (
    <fieldset className="space-y-2">
      <legend>Crossing exceptions</legend>
      <Input aria-label="Crossing ID for exception" placeholder="L0:R0/L1:R1" value={id}
        onChange={(e) => setId(e.target.value)} />
      <div className="flex flex-wrap gap-1">
        <Button type="button" size="sm" disabled={!valid} onClick={() => change(key, "exclude")}>Exclude</Button>
        <Button type="button" size="sm" disabled={!valid} onClick={() => change(key, rule.hmax)}>Override size</Button>
      </div>
      {entries.map((hitId) => (
        <div className="flex items-end gap-1" key={hitId}>
          {omitted.has(hitId)
            ? <span>{hitId} · Excluded</span>
            : <Scalar label={hitId} value={overrides[hitId]} update={(v) => change(hitId, v ?? null)} />}
          <Button size="sm" type="button" aria-label={"Reset " + hitId} onClick={() => change(hitId, null)}>Reset</Button>
        </div>
      ))}
    </fieldset>
  );
}

export function LocalRuleInputs({ rule, objectId, objects, patch }: {
  rule: LocalMeshRule;
  objectId: string;
  objects: NonNullable<SceneResource["objects"]>;
  patch: (change: Partial<LocalMeshRule>) => void;
}) {
  const t = rule.target;
  const target = (change: Partial<LocalMeshTarget>) => patch({ target: { ...t, ...change } });
  const optionalRadius = ["caps", "point", "crossing", "layers"].includes(t.kind);
  const regions = objects.find((o) => o.id === objectId)?.regions ?? [];
  return (
    <div className="space-y-2">
      <div className="flex items-center gap-2">
        <Input aria-label="Rule name" value={rule.name ?? ""} onChange={(e) => patch({ name: e.target.value })} />
        <Switch aria-label="Enable local rule" checked={rule.enabled} onCheckedChange={(enabled) => patch({ enabled })} />
      </div>
      <div className="grid grid-cols-2 gap-2">
        <ChoiceField label="Target" options={Object.entries(localMeshTargetNames)} value={t.kind}
          onChange={(kind) => patch({
            target: defaultLocalMeshTarget(kind as LocalMeshTarget["kind"], rule.hmax),
            exclude: undefined, overrides: undefined,
          })} />
        {t.kind !== "cad" && <ChoiceField label="Coordinates" options={[["world","World"],["object","Object"]]} value={rule.frame}
          onChange={(value) => patch({ frame: value as LocalMeshRule["frame"] })} />}
        <Scalar label="Max size" value={rule.hmax} update={(v) => patch({ hmax: v })} />
        {!(t.kind === "cad" && t.level === "domain") && <Scalar label="Transition" value={rule.transition} update={(v) => patch({ transition: v })} />}
      </div>
      {t.kind === "pair" && <>
        {t.shared_only && <ChoiceField label="First object" value={t.first_id}
          options={objects.filter((o) => o.role === "magnet" && o.id !== t.other_id)
            .map((o) => [o.id, o.name ? o.name + " · " + o.id : o.id])}
          onChange={(first_id) => target({ first_id })} />}
        <ChoiceField label="Second object" value={t.other_id}
          options={objects.filter((o) => (!o.role || o.role === "magnet") && o.id !== (t.first_id ?? objectId))
            .map((o) => [o.id, o.name ? o.name + " · " + o.id : o.id])}
          onChange={(other_id) => target({ other_id })} />
        {t.shared_only ? <p className="text-fm-muted">Shared faces only. Build skips nonadjacent pairs.</p> : (
          <label className="flex items-center gap-2">
          <Switch checked={!!t.center} onCheckedChange={(enabled) => target({
            center: enabled ? [0,0,0] : undefined, radius: enabled ? 4 * rule.hmax : undefined,
          })} />Limit to one neighborhood
          </label>
        )}
        {t.center && <p className="text-fm-muted">
          The anchor must contain one connected contact or gap. Rebind it if the patch disappears or splits.
          Gap identification uses face-connected Tet4 centroids within the thickness of both surfaces.
        </p>}
      </>}
      {t.kind === "region" && <ChoiceField label="Region" value={t.region_id}
        options={regions.flatMap((r): Choice[] => r.region_id && r.enabled !== false ? [[r.region_id, r.name]] : [])}
        onChange={(region_id) => target({ region_id })} />}
      {t.kind === "crossing" && (
        <label className="block">Crossing ID
          <Input value={t.hit_id ?? ""} placeholder="L0:R0/L1:R0" onChange={(e) => target({ hit_id: e.target.value })} />
        </label>
      )}
      {(t.kind === "layers" || t.kind === "caps") && (
        <Scalar label={t.kind === "layers" ? "First layer (blank for all pairs)" : "Layer (blank for all)"}
          value={t.layer} optional length={false} update={(layer) => target({ layer })} />
      )}
      {(t.kind === "layers" || t.kind === "crossing") && (
        <div className="grid grid-cols-2 gap-2">
          <ChoiceField label="Zone" options={[["core","Core"],["rim","Rim"],["air","Air"]]} value={t.zone ?? "core"}
            onChange={(v) => target({ zone: v as LocalMeshTarget["zone"] })} />
          <ChoiceField label="Geometry state" options={[["gap","Gap"],["tangent","Tangent"],["overlap","Overlap"]]}
            value={t.state} onChange={(v) => target({ state: v as LocalMeshTarget["state"] })} />
        </div>
      )}
      {Array.isArray(t.center) && <Vector label={t.kind === "edge" ? "Start" : "Center"}
        value={t.center} update={(center) => target({ center })} />}
      {Array.isArray(t.end) && <Vector label="End" value={t.end} update={(end) => target({ end })} />}
      {Array.isArray(t.size) && <Vector label="Box size" value={t.size} update={(size) => target({ size })} />}
      {Array.isArray(t.axis) && <Vector label={t.kind === "surface" ? "Normal" : "Axis"}
        value={t.axis} update={(axis) => target({ axis })} length={false} />}
      {(t.radius != null || optionalRadius) && <Scalar label="Radius" value={t.radius}
        optional={optionalRadius} update={(radius) => target({ radius })} />}
      {t.kind === "cylinder" && <Scalar label="Height" value={t.height} update={(height) => target({ height })} />}
      {(t.kind === "surface" || t.kind === "wall" || t.kind === "pair" || t.zone === "rim") && <Scalar label="Thickness" value={t.thickness}
        optional update={(thickness) => target({ thickness })} />}
      {t.kind === "wall" && <Scalar label="Elements through thickness" value={t.through_thickness_elements}
        optional length={false} update={(through_thickness_elements) => target({ through_thickness_elements })} />}
      {t.kind === "layers" && <CrossingExceptions rule={rule} patch={patch} />}
      {rule.field_origin && Number.isFinite(rule.field_origin.angle_rad) && <p className="break-all text-fm-muted">
        Static suggestion · {(rule.field_origin.angle_rad * 180 / Math.PI).toFixed(2)}° ·{" "}
        {Number((rule.field_origin.edge_length_m * 1e9).toPrecision(5))} nm ·{" "}
        {String(rule.field_origin.part_id)} · field {String(rule.field_origin.field_revision)} ·{" "}
        {String(rule.field_origin.generation_id)}
      </p>}
      {rule.origin && typeof rule.origin.metric === "string" && typeof rule.origin.generation_id === "string" && Number.isSafeInteger(rule.origin.element_index) && <p className="break-all text-fm-muted">
        Quality · {rule.origin.metric} · element {rule.origin.element_index} · {rule.origin.generation_id}
      </p>}
    </div>
  );
}
