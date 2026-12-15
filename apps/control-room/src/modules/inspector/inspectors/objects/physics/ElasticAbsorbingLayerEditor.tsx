"use client";

import type { JsonObject } from "@/kernel/api/apiTypes";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";
import { Input } from "@/shared/ui/Input";
import { NumericDraftInput } from "@/shared/ui/NumericDraftInput";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/shared/ui/Select";
import { Switch } from "@/shared/ui/Switch";

function record(value: unknown): JsonObject | null {
  return value !== null && typeof value === "object" && !Array.isArray(value)
    ? value as JsonObject
    : null;
}

function numberValue(value: unknown, fallback: number): number {
  return typeof value === "number" && Number.isFinite(value) ? value : fallback;
}

function vectorValue(value: unknown): [number, number, number] {
  if (Array.isArray(value) && value.length === 3 && value.every((part) => typeof part === "number" && Number.isFinite(part))) {
    return [value[0] as number, value[1] as number, value[2] as number];
  }
  return [0, 0, 0];
}

function VectorFields({
  label,
  value,
  disabled,
  onCommit,
}: {
  label: string;
  value: unknown;
  disabled: boolean;
  onCommit: (next: [number, number, number]) => void;
}) {
  const vector = vectorValue(value);
  return (
    <div className="flex flex-col gap-1 text-[var(--fm-text-muted)]">
      <span>{label} [x, y, z] {label === "Plane origin" || label === "Center" ? "(m)" : "(unit direction)"}</span>
      <div className="grid grid-cols-3 gap-1">
        {vector.map((component, index) => (
          <NumericDraftInput
            key={index}
            aria-label={`${label} ${["x", "y", "z"][index]}`}
            value={component}
            disabled={disabled}
            commitOnChange
            onCommit={(next) => {
              if (next === null) return;
              const updated = [...vector] as [number, number, number];
              updated[index] = next;
              onCommit(updated);
            }}
          />
        ))}
      </div>
    </div>
  );
}

function defaultGeometry(kind: string): JsonObject {
  switch (kind) {
    case "plane": return { kind, origin: [0, 0, 0], normal: [1, 0, 0] };
    case "cylinder": return { kind, center: [0, 0, 0], axis: [0, 0, 1], radius_m: 1e-6, direction: "outward" };
    case "sphere": return { kind, center: [0, 0, 0], radius_m: 1e-6, direction: "outward" };
    case "region_boundary": return { kind, region_id: "region" };
    case "expression": return { kind, expression: "x" };
    default: return { kind: "faces", faces: ["x+"] };
  }
}

export function defaultElasticAbsorbingLayer(): JsonObject {
  return {
    layer_id: "elastic_absorber",
    name: "Elastic absorbing layer",
    enabled: true,
    frame: "object",
    total_width_m: 100e-9,
    ramp_width_m: 80e-9,
    max_damping: 0,
    target_reflection: 0.01,
    profile: "smootherstep",
    geometry: { kind: "faces", faces: ["x+"] },
  };
}

export function ElasticAbsorbingLayerEditor({
  value,
  onChange,
  readOnly = false,
  isFemLane = false,
}: {
  value: JsonObject | null;
  onChange: (next: JsonObject | null) => void;
  readOnly?: boolean;
  isFemLane?: boolean;
}) {
  if (!value) {
    return (
      <Button
        size="sm"
        type="button"
        variant="secondary"
        disabled={readOnly}
        data-testid="add-elastic-absorbing-layer"
        onClick={() => onChange(defaultElasticAbsorbingLayer())}
      >
        Add elastic absorbing layer
      </Button>
    );
  }

  const geometry = record(value.geometry) ?? {};
  const geometryKinds = ["faces", "plane", "cylinder", "sphere", "region_boundary", "expression"];
  const geometryKind = typeof geometry.kind === "string" && geometryKinds.includes(geometry.kind)
    ? geometry.kind
    : "unknown";
  const faces = Array.isArray(geometry.faces)
    ? geometry.faces.filter((face): face is string => typeof face === "string")
    : [];
  const profile = typeof value.profile === "string" ? value.profile : "smootherstep";
  const frame = value.frame === "universe" ? "universe" : "object";
  const useReflection = typeof value.target_reflection === "number";

  const width = numberValue(value.total_width_m, 0);
  const ramp = numberValue(value.ramp_width_m, 0);
  const warnings = [];
  if (!(ramp > 0 && ramp <= width)) warnings.push("Ramp width must be positive and no larger than total width.");
  if (geometry.direction === "outward" && width > numberValue(geometry.radius_m, 0)) {
    warnings.push("The total width of an outward band cannot exceed its radius.");
  }
  if (isFemLane && geometryKind !== "faces") warnings.push("FEM supports face layers only.");
  if (geometryKind === "region_boundary" || value.region_id != null) {
    warnings.push("Mechanical layers cannot use a region mask or region boundary.");
  }
  if (geometryKind !== "faces" && frame === "object") warnings.push("Non-face layers require the universe frame.");
  if (profile === "custom" && (isFemLane || useReflection)) {
    warnings.push("Custom profiles require FDM with an explicit peak damping rate.");
  }

  const patch = (delta: JsonObject) => onChange({ ...value, ...delta });
  const patchGeometry = (delta: JsonObject) =>
    onChange({ ...value, geometry: { ...geometry, ...delta } });
  const setAttenuation = (next: "max_damping" | "target_reflection") => {
    const updated = { ...value };
    if (next === "target_reflection") {
      updated.max_damping = 0;
      updated.target_reflection = 0.01;
    } else {
      delete updated.target_reflection;
      const currentDamping = numberValue(value.max_damping, 0);
      updated.max_damping = currentDamping > 0 ? currentDamping : 1e11;
    }
    onChange(updated);
  };

  return (
    <div className="flex flex-col gap-2 rounded-[var(--fm-radius-md)] border border-[var(--fm-border)] bg-[var(--fm-surface-1)] p-2.5 text-xs" data-testid="elastic-absorbing-layer-editor">
      <div className="flex items-center justify-between gap-2">
        <div className="flex items-center gap-2 text-[var(--fm-text)]">
          <strong>Elastic spatial absorbing layer</strong>
          <Badge variant="secondary">SpatialAbsorbingLayer</Badge>
        </div>
        <Switch
          aria-label="Enable elastic absorbing layer"
          checked={value.enabled !== false}
          disabled={readOnly}
          onCheckedChange={(enabled) => patch({ enabled })}
        />
      </div>
      <p className="text-[var(--fm-text-muted)]">
        Peak damping is a mass-proportional rate in s⁻¹. Target reflection is an amplitude ratio between 0 and 1.
        It estimates the rate from wave speed and the ramp integral. Verify reflection with a pulse.
      </p>
      {warnings.length > 0 && value.enabled !== false && (
        <p role="alert" className="text-[var(--fm-text-warning)]">{warnings.join(" ")}</p>
      )}
      {value.region_id != null && (
        <Button size="sm" type="button" disabled={readOnly} variant="secondary" onClick={() => {
          const updated = { ...value };
          delete updated.region_id;
          onChange(updated);
        }}>Remove region mask {String(value.region_id)}</Button>
      )}
      <div className="grid grid-cols-2 gap-2">
        <label className="flex flex-col gap-1 text-[var(--fm-text-muted)]">
          <span>Layer ID</span>
          <Input aria-label="Elastic ABL layer ID" value={String(value.layer_id ?? "")}
            disabled={readOnly} onChange={(event) => patch({ layer_id: event.target.value })} />
        </label>
        <label className="flex flex-col gap-1 text-[var(--fm-text-muted)]">
          <span>Name</span>
          <Input aria-label="Elastic ABL name" value={String(value.name ?? "")}
            disabled={readOnly} onChange={(event) => patch({ name: event.target.value })} />
        </label>
        <label className="flex flex-col gap-1 text-[var(--fm-text-muted)]">
          <span>Total width [nm]</span>
          <NumericDraftInput aria-label="Elastic ABL total width nm" value={numberValue(value.total_width_m, 0) * 1e9}
            min={1e-9} disabled={readOnly} commitOnChange
            onCommit={(next) => next !== null && patch({ total_width_m: next * 1e-9 })} />
        </label>
        <label className="flex flex-col gap-1 text-[var(--fm-text-muted)]">
          <span>Ramp width [nm]</span>
          <NumericDraftInput aria-label="Elastic ABL ramp width nm" value={numberValue(value.ramp_width_m, 0) * 1e9}
            min={1e-9} disabled={readOnly} commitOnChange
            onCommit={(next) => next !== null && patch({ ramp_width_m: next * 1e-9 })} />
        </label>
        <label className="flex flex-col gap-1 text-[var(--fm-text-muted)]">
          <span>Attenuation parameter</span>
          <Select disabled={readOnly} value={useReflection ? "target_reflection" : "max_damping"}
            onValueChange={(next) => setAttenuation(next as "max_damping" | "target_reflection")}>
            <SelectTrigger aria-label="Elastic ABL attenuation parameter"><SelectValue /></SelectTrigger>
            <SelectContent>
              <SelectItem value="max_damping">Peak damping</SelectItem>
              <SelectItem value="target_reflection" disabled={profile === "custom"}>Target reflection</SelectItem>
            </SelectContent>
          </Select>
        </label>
        <label className="flex flex-col gap-1 text-[var(--fm-text-muted)]">
          <span>{useReflection ? "Target reflection (0–1)" : "Peak damping [s⁻¹]"}</span>
          <NumericDraftInput aria-label={useReflection ? "Elastic ABL target reflection" : "Elastic ABL max damping"}
            value={numberValue(useReflection ? value.target_reflection : value.max_damping, useReflection ? 0.01 : 0)}
            min={useReflection ? 1e-12 : 0} max={useReflection ? 1 - 1e-12 : undefined} disabled={readOnly} commitOnChange
            onCommit={(next) => next !== null && patch(useReflection ? { target_reflection: next } : { max_damping: next })} />
        </label>
        <label className="flex flex-col gap-1 text-[var(--fm-text-muted)]">
          <span>Ramp profile</span>
          <Select disabled={readOnly} value={profile} onValueChange={(next) => {
            const updated: JsonObject = { ...value, profile: next };
            if (next === "custom") updated.expression ??= "u*u";
            else delete updated.expression;
            onChange(updated);
          }}>
            <SelectTrigger aria-label="Elastic ABL ramp profile"><SelectValue /></SelectTrigger>
            <SelectContent>
              {(["linear", "quadratic", "smootherstep", "logarithmic", "tanh", "custom"] as const).map((kind) =>
                <SelectItem key={kind} value={kind} disabled={kind === "custom" && (isFemLane || useReflection)}>{kind}</SelectItem>)}
            </SelectContent>
          </Select>
        </label>
        <label className="flex flex-col gap-1 text-[var(--fm-text-muted)]">
          <span>Coordinate frame</span>
          <Select disabled={readOnly} value={frame} onValueChange={(next) => patch({ frame: next })}>
            <SelectTrigger aria-label="Elastic ABL coordinate frame"><SelectValue /></SelectTrigger>
            <SelectContent><SelectItem value="object" disabled={geometryKind !== "faces"}>Object</SelectItem><SelectItem value="universe">Universe</SelectItem></SelectContent>
          </Select>
        </label>
        <label className="flex flex-col gap-1 text-[var(--fm-text-muted)]">
          <span>Layer geometry</span>
          <Select
            disabled={readOnly}
            value={geometryKind}
            onValueChange={(next) => patch({
              geometry: defaultGeometry(next), frame: next === "faces" ? frame : "universe",
            })}
          >
            <SelectTrigger aria-label="Elastic ABL geometry"><SelectValue /></SelectTrigger>
            <SelectContent>
              {geometryKind === "unknown" ? (
                <SelectItem value="unknown" disabled>Unknown ({String(geometry.kind)})</SelectItem>
              ) : null}
              {geometryKinds.map((kind) => <SelectItem key={kind} value={kind}
                disabled={kind === "region_boundary" || (isFemLane && kind !== "faces")}>{kind}</SelectItem>)}
            </SelectContent>
          </Select>
        </label>
        {geometryKind === "faces" ? (
          <fieldset className="col-span-2 grid grid-cols-6 gap-1">
            <legend>Absorbing faces</legend>
            {["x-", "x+", "y-", "y+", "z-", "z+"].map((face) => {
              const selected = faces.includes(face);
              return (
                <Button key={face} type="button" size="sm" variant={selected ? "secondary" : "ghost"}
                  aria-label={"Elastic ABL face " + face} aria-pressed={selected}
                  disabled={readOnly || (selected && faces.length === 1)}
                  onClick={() => patchGeometry({
                    faces: selected ? faces.filter((item) => item !== face) : [...faces, face],
                  })}>{face}</Button>
              );
            })}
          </fieldset>
        ) : null}
        {geometryKind === "plane" ? (
          <>
            <VectorFields label="Plane origin" value={geometry.origin} disabled={readOnly}
              onCommit={(origin) => patchGeometry({ origin })} />
            <VectorFields label="Plane normal" value={geometry.normal} disabled={readOnly}
              onCommit={(normal) => patchGeometry({ normal })} />
          </>
        ) : null}
        {geometryKind === "cylinder" || geometryKind === "sphere" ? (
          <>
            <VectorFields label="Center" value={geometry.center} disabled={readOnly}
              onCommit={(center) => patchGeometry({ center })} />
            {geometryKind === "cylinder" ? (
              <VectorFields label="Axis" value={geometry.axis} disabled={readOnly}
                onCommit={(axis) => patchGeometry({ axis })} />
            ) : null}
            <label className="flex flex-col gap-1 text-[var(--fm-text-muted)]">
              <span>Radius [nm]</span>
              <NumericDraftInput aria-label="Elastic ABL geometry radius nm"
                value={numberValue(geometry.radius_m, 0) * 1e9} min={1e-9} disabled={readOnly} commitOnChange
                onCommit={(next) => next !== null && patchGeometry({ radius_m: next * 1e-9 })} />
            </label>
            <label className="flex flex-col gap-1 text-[var(--fm-text-muted)]">
              <span>Band direction</span>
              <Select disabled={readOnly} value={geometry.direction === "inward" ? "inward" : "outward"}
                onValueChange={(next) => patchGeometry({ direction: next })}>
                <SelectTrigger aria-label="Elastic ABL radial direction"><SelectValue /></SelectTrigger>
                <SelectContent><SelectItem value="outward">Outward</SelectItem><SelectItem value="inward">Inward</SelectItem></SelectContent>
              </Select>
            </label>
          </>
        ) : null}
        {geometryKind === "region_boundary" ? (
          <label className="col-span-2 flex flex-col gap-1 text-[var(--fm-text-muted)]">
            <span>Region ID</span>
            <Input aria-label="Elastic ABL region ID" value={String(geometry.region_id ?? "")}
              disabled={readOnly} onChange={(event) => patchGeometry({ region_id: event.target.value })} />
          </label>
        ) : null}
        {geometryKind === "expression" ? (
          <label className="col-span-2 flex flex-col gap-1 text-[var(--fm-text-muted)]">
            <span>Distance expression d(x, y, z) [m]</span>
            <Input aria-label="Elastic ABL distance expression" value={String(geometry.expression ?? "")}
              disabled={readOnly} onChange={(event) => patchGeometry({ expression: event.target.value })} />
          </label>
        ) : null}
        {geometryKind === "unknown" ? (
          <p className="col-span-2 text-[var(--fm-text-muted)]" data-testid="elastic-abl-geometry-preserved">
            Unknown geometry “{String(geometry.kind)}” is preserved until you select a supported geometry.
          </p>
        ) : null}
        {profile === "custom" ? (
          <label className="col-span-2 flex flex-col gap-1 text-[var(--fm-text-muted)]">
            <span>Profile expression p(u)</span>
            <Input aria-label="Elastic ABL profile expression" value={String(value.expression ?? "")}
              disabled={readOnly} onChange={(event) => patch({ expression: event.target.value })} />
          </label>
        ) : null}
      </div>
      <div className="flex justify-end">
        <Button size="sm" type="button" variant="ghost" disabled={readOnly}
          onClick={() => onChange(null)}>Remove elastic absorbing layer</Button>
      </div>
    </div>
  );
}
