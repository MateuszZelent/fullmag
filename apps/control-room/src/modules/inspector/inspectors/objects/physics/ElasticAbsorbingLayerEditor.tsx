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
        {(["x", "y", "z"] as const).map((axis, index) => (
          <NumericDraftInput
            key={axis}
            aria-label={`${label} ${axis}`}
            value={vector[index]}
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

function defaultElasticAbsorbingLayer(): JsonObject {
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

const GEOMETRY_KINDS = ["faces", "plane", "cylinder", "sphere", "region_boundary", "expression"] as const;
type GeometryKind = (typeof GEOMETRY_KINDS)[number];
type GeometrySelection = GeometryKind | "unknown";

function geometryKindOf(geometry: JsonObject): GeometrySelection {
  return typeof geometry.kind === "string" && (GEOMETRY_KINDS as readonly string[]).includes(geometry.kind)
    ? geometry.kind as GeometryKind
    : "unknown";
}

function absorbingLayerWarnings({
  value,
  geometry,
  geometryKind,
  profile,
  frame,
  useReflection,
  isFemLane,
}: {
  value: JsonObject;
  geometry: JsonObject;
  geometryKind: GeometrySelection;
  profile: string;
  frame: string;
  useReflection: boolean;
  isFemLane: boolean;
}): string[] {
  const width = numberValue(value.total_width_m, 0);
  const ramp = numberValue(value.ramp_width_m, 0);
  const warnings: string[] = [];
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
  return warnings;
}

function patchLayer(value: JsonObject, onChange: (next: JsonObject | null) => void, delta: JsonObject) {
  onChange({ ...value, ...delta });
}

function patchLayerGeometry(
  value: JsonObject,
  geometry: JsonObject,
  onChange: (next: JsonObject | null) => void,
  delta: JsonObject,
) {
  onChange({ ...value, geometry: { ...geometry, ...delta } });
}

function attenuationUpdate(value: JsonObject, next: "max_damping" | "target_reflection"): JsonObject {
  const updated = { ...value };
  if (next === "target_reflection") {
    updated.max_damping = 0;
    updated.target_reflection = 0.01;
  } else {
    delete updated.target_reflection;
    const currentDamping = numberValue(value.max_damping, 0);
    updated.max_damping = currentDamping > 0 ? currentDamping : 1e11;
  }
  return updated;
}

function profileUpdate(value: JsonObject, profile: string): JsonObject {
  const updated: JsonObject = { ...value, profile };
  if (profile === "custom") updated.expression ??= "u*u";
  else delete updated.expression;
  return updated;
}

function geometryUpdate(value: JsonObject, frame: string, kind: string): JsonObject {
  return { ...value, geometry: defaultGeometry(kind), frame: kind === "faces" ? frame : "universe" };
}

function removeRegionMask(value: JsonObject, onChange: (next: JsonObject | null) => void) {
  const updated = { ...value };
  delete updated.region_id;
  onChange(updated);
}

function LayerBasicsFields({
  value,
  onChange,
  readOnly,
}: {
  value: JsonObject;
  onChange: (next: JsonObject | null) => void;
  readOnly: boolean;
}) {
  return (
    <>
      <label className="flex flex-col gap-1 text-[var(--fm-text-muted)]">
        <span>Layer ID</span>
        <Input aria-label="Elastic ABL layer ID" value={String(value.layer_id ?? "")}
          disabled={readOnly} onChange={(event) => patchLayer(value, onChange, { layer_id: event.target.value })} />
      </label>
      <label className="flex flex-col gap-1 text-[var(--fm-text-muted)]">
        <span>Name</span>
        <Input aria-label="Elastic ABL name" value={String(value.name ?? "")}
          disabled={readOnly} onChange={(event) => patchLayer(value, onChange, { name: event.target.value })} />
      </label>
      <label className="flex flex-col gap-1 text-[var(--fm-text-muted)]">
        <span>Total width [nm]</span>
        <NumericDraftInput aria-label="Elastic ABL total width nm" value={numberValue(value.total_width_m, 0) * 1e9}
          min={1e-9} disabled={readOnly} commitOnChange
          onCommit={(next) => next !== null && patchLayer(value, onChange, { total_width_m: next * 1e-9 })} />
      </label>
      <label className="flex flex-col gap-1 text-[var(--fm-text-muted)]">
        <span>Ramp width [nm]</span>
        <NumericDraftInput aria-label="Elastic ABL ramp width nm" value={numberValue(value.ramp_width_m, 0) * 1e9}
          min={1e-9} disabled={readOnly} commitOnChange
          onCommit={(next) => next !== null && patchLayer(value, onChange, { ramp_width_m: next * 1e-9 })} />
      </label>
    </>
  );
}

function AttenuationFields({
  value,
  useReflection,
  profile,
  onChange,
  readOnly,
}: {
  value: JsonObject;
  useReflection: boolean;
  profile: string;
  onChange: (next: JsonObject | null) => void;
  readOnly: boolean;
}) {
  const nextKind = useReflection ? "target_reflection" : "max_damping";
  return (
    <>
      <label className="flex flex-col gap-1 text-[var(--fm-text-muted)]">
        <span>Attenuation parameter</span>
        <Select disabled={readOnly} value={nextKind}
          onValueChange={(next) => onChange(attenuationUpdate(value, next as "max_damping" | "target_reflection"))}>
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
          onCommit={(next) => next !== null && patchLayer(value, onChange, useReflection
            ? { target_reflection: next }
            : { max_damping: next })} />
      </label>
    </>
  );
}

function LayerChoiceFields({
  value,
  profile,
  frame,
  geometryKind,
  isFemLane,
  useReflection,
  onChange,
  readOnly,
}: {
  value: JsonObject;
  profile: string;
  frame: string;
  geometryKind: GeometrySelection;
  isFemLane: boolean;
  useReflection: boolean;
  onChange: (next: JsonObject | null) => void;
  readOnly: boolean;
}) {
  return (
    <>
      <label className="flex flex-col gap-1 text-[var(--fm-text-muted)]">
        <span>Ramp profile</span>
        <Select disabled={readOnly} value={profile}
          onValueChange={(next) => onChange(profileUpdate(value, next))}>
          <SelectTrigger aria-label="Elastic ABL ramp profile"><SelectValue /></SelectTrigger>
          <SelectContent>
            {(["linear", "quadratic", "smootherstep", "logarithmic", "tanh", "custom"] as const).map((kind) =>
              <SelectItem key={kind} value={kind} disabled={kind === "custom" && (isFemLane || useReflection)}>{kind}</SelectItem>)}
          </SelectContent>
        </Select>
      </label>
      <label className="flex flex-col gap-1 text-[var(--fm-text-muted)]">
        <span>Coordinate frame</span>
        <Select disabled={readOnly} value={frame} onValueChange={(next) => patchLayer(value, onChange, { frame: next })}>
          <SelectTrigger aria-label="Elastic ABL coordinate frame"><SelectValue /></SelectTrigger>
          <SelectContent>
            <SelectItem value="object" disabled={geometryKind !== "faces"}>Object</SelectItem>
            <SelectItem value="universe">Universe</SelectItem>
          </SelectContent>
        </Select>
      </label>
      <label className="flex flex-col gap-1 text-[var(--fm-text-muted)]">
        <span>Layer geometry</span>
        <Select disabled={readOnly} value={geometryKind}
          onValueChange={(next) => onChange(geometryUpdate(value, frame, next))}>
          <SelectTrigger aria-label="Elastic ABL geometry"><SelectValue /></SelectTrigger>
          <SelectContent>
            {geometryKind === "unknown" ? (
              <SelectItem value="unknown" disabled>Unknown ({String(record(value.geometry)?.kind)})</SelectItem>
            ) : null}
            {GEOMETRY_KINDS.map((kind) => <SelectItem key={kind} value={kind}
              disabled={kind === "region_boundary" || (isFemLane && kind !== "faces")}>{kind}</SelectItem>)}
          </SelectContent>
        </Select>
      </label>
    </>
  );
}

function GeometryFields({
  value,
  geometry,
  geometryKind,
  faces,
  readOnly,
  onChange,
}: {
  value: JsonObject;
  geometry: JsonObject;
  geometryKind: GeometrySelection;
  faces: string[];
  readOnly: boolean;
  onChange: (next: JsonObject | null) => void;
}) {
  if (geometryKind === "unknown") {
    return (
      <p className="col-span-2 text-[var(--fm-text-muted)]" data-testid="elastic-abl-geometry-preserved">
        Unknown geometry “{String(geometry.kind)}” is preserved until you select a supported geometry.
      </p>
    );
  }

  if (geometryKind === "faces") {
    return (
      <fieldset className="col-span-2 grid grid-cols-6 gap-1">
        <legend>Absorbing faces</legend>
        {["x-", "x+", "y-", "y+", "z-", "z+"].map((face) => {
          const selected = faces.includes(face);
          const nextFaces = selected ? faces.filter((item) => item !== face) : [...faces, face];
          return (
            <Button key={face} type="button" size="sm" variant={selected ? "secondary" : "ghost"}
              aria-label={"Elastic ABL face " + face} aria-pressed={selected}
              disabled={readOnly || (selected && faces.length === 1)}
              onClick={() => patchLayerGeometry(value, geometry, onChange, { faces: nextFaces })}>{face}</Button>
          );
        })}
      </fieldset>
    );
  }

  if (geometryKind === "plane") {
    return (
      <>
        <VectorFields label="Plane origin" value={geometry.origin} disabled={readOnly}
          onCommit={(origin) => patchLayerGeometry(value, geometry, onChange, { origin })} />
        <VectorFields label="Plane normal" value={geometry.normal} disabled={readOnly}
          onCommit={(normal) => patchLayerGeometry(value, geometry, onChange, { normal })} />
      </>
    );
  }

  if (geometryKind === "cylinder" || geometryKind === "sphere") {
    return (
      <>
        <VectorFields label="Center" value={geometry.center} disabled={readOnly}
          onCommit={(center) => patchLayerGeometry(value, geometry, onChange, { center })} />
        {geometryKind === "cylinder" && (
          <VectorFields label="Axis" value={geometry.axis} disabled={readOnly}
            onCommit={(axis) => patchLayerGeometry(value, geometry, onChange, { axis })} />
        )}
        <label className="flex flex-col gap-1 text-[var(--fm-text-muted)]">
          <span>Radius [nm]</span>
          <NumericDraftInput aria-label="Elastic ABL geometry radius nm"
            value={numberValue(geometry.radius_m, 0) * 1e9} min={1e-9} disabled={readOnly} commitOnChange
            onCommit={(next) => next !== null && patchLayerGeometry(value, geometry, onChange, { radius_m: next * 1e-9 })} />
        </label>
        <label className="flex flex-col gap-1 text-[var(--fm-text-muted)]">
          <span>Band direction</span>
          <Select disabled={readOnly} value={geometry.direction === "inward" ? "inward" : "outward"}
            onValueChange={(next) => patchLayerGeometry(value, geometry, onChange, { direction: next })}>
            <SelectTrigger aria-label="Elastic ABL radial direction"><SelectValue /></SelectTrigger>
            <SelectContent><SelectItem value="outward">Outward</SelectItem><SelectItem value="inward">Inward</SelectItem></SelectContent>
          </Select>
        </label>
      </>
    );
  }

  if (geometryKind === "region_boundary") {
    return (
      <label className="col-span-2 flex flex-col gap-1 text-[var(--fm-text-muted)]">
        <span>Region ID</span>
        <Input aria-label="Elastic ABL region ID" value={String(geometry.region_id ?? "")}
          disabled={readOnly}
          onChange={(event) => patchLayerGeometry(value, geometry, onChange, { region_id: event.target.value })} />
      </label>
    );
  }

  return (
    <label className="col-span-2 flex flex-col gap-1 text-[var(--fm-text-muted)]">
      <span>Distance expression d(x, y, z) [m]</span>
      <Input aria-label="Elastic ABL distance expression" value={String(geometry.expression ?? "")}
        disabled={readOnly}
        onChange={(event) => patchLayerGeometry(value, geometry, onChange, { expression: event.target.value })} />
    </label>
  );
}

function CustomProfileField({ value, onChange, readOnly }: {
  value: JsonObject;
  onChange: (next: JsonObject | null) => void;
  readOnly: boolean;
}) {
  if (value.profile !== "custom") return null;
  return (
    <label className="col-span-2 flex flex-col gap-1 text-[var(--fm-text-muted)]">
      <span>Profile expression p(u)</span>
      <Input aria-label="Elastic ABL profile expression" value={String(value.expression ?? "")}
        disabled={readOnly} onChange={(event) => patchLayer(value, onChange, { expression: event.target.value })} />
    </label>
  );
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
  const geometryKind = geometryKindOf(geometry);
  const faces = Array.isArray(geometry.faces)
    ? geometry.faces.filter((face): face is string => typeof face === "string")
    : [];
  const profile = typeof value.profile === "string" ? value.profile : "smootherstep";
  const frame = value.frame === "universe" ? "universe" : "object";
  const useReflection = typeof value.target_reflection === "number";
  const warnings = absorbingLayerWarnings({
    value,
    geometry,
    geometryKind,
    profile,
    frame,
    useReflection,
    isFemLane,
  });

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
          onCheckedChange={(enabled) => patchLayer(value, onChange, { enabled })}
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
        <Button size="sm" type="button" disabled={readOnly} variant="secondary"
          onClick={() => removeRegionMask(value, onChange)}>
          Remove region mask {String(value.region_id)}
        </Button>
      )}
      <div className="grid grid-cols-2 gap-2">
        <LayerBasicsFields value={value} onChange={onChange} readOnly={readOnly} />
        <AttenuationFields value={value} useReflection={useReflection} profile={profile}
          onChange={onChange} readOnly={readOnly} />
        <LayerChoiceFields value={value} profile={profile} frame={frame} geometryKind={geometryKind}
          isFemLane={isFemLane} useReflection={useReflection} onChange={onChange} readOnly={readOnly} />
        <GeometryFields value={value} geometry={geometry} geometryKind={geometryKind} faces={faces}
          readOnly={readOnly} onChange={onChange} />
        <CustomProfileField value={value} onChange={onChange} readOnly={readOnly} />
      </div>
      <div className="flex justify-end">
        <Button size="sm" type="button" variant="ghost" disabled={readOnly}
          onClick={() => onChange(null)}>Remove elastic absorbing layer</Button>
      </div>
    </div>
  );
}
