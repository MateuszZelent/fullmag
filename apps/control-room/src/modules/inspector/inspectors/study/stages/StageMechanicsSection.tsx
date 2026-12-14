"use client";

import { Waves } from "lucide-react";

import type { JsonObject, JsonValue } from "@/kernel/api/apiTypes";
import { Input } from "@/shared/ui/Input";
import {
  Select, SelectContent, SelectItem, SelectTrigger, SelectValue,
} from "@/shared/ui/Select";
import { Switch } from "@/shared/ui/Switch";

import {
  asMechanicalRecord, FDM_SCHEMES, FEM_SCHEMES, mechanicsMode, PREVIOUS_RELAX,
  editMechanicalSetting, newtonKeys, readMechanicalSetting, spectralFieldsFor, type MechanicalStage,
} from "../../../panels/stageMechanics";
import type { InspectorSectionSpec } from "../../../template";

type Fields = { preservedMechanics?: JsonObject };
type Props = {
  kind: MechanicalStage;
  backend?: string;
  values: JsonObject;
  onChange: (next: JsonObject) => void;
};

function withField(values: JsonObject, key: string, value: JsonValue | undefined) {
  const next = { ...values };
  if (value === undefined || value === "") delete next[key];
  else next[key] = value;
  return next;
}

function Choice({ label, value, options, onChange }: {
  label: string;
  value: string;
  options: Record<string, string>;
  onChange: (next: string) => void;
}) {
  return (
    <div className="grid gap-1">
      <span>{label}</span>
      <Select value={value} onValueChange={onChange}>
        <SelectTrigger aria-label={label}><SelectValue /></SelectTrigger>
        <SelectContent>
          {!(value in options) && <SelectItem value={value} disabled>{value} (imported)</SelectItem>}
          {Object.entries(options).map(([id, title]) =>
            <SelectItem key={id} value={id}>{title}</SelectItem>)}
        </SelectContent>
      </Select>
    </div>
  );
}

function Entry({ label, value, onChange, placeholder }: {
  label: string;
  value: JsonValue | undefined;
  onChange: (value: string) => void;
  placeholder?: string;
}) {
  return (
    <label className="grid gap-1">
      <span>{label}</span>
      <Input
        aria-label={label}
        autoComplete="off"
        className="font-mono"
        placeholder={placeholder}
        value={String(value ?? "")}
        onChange={(event) => onChange(event.target.value)}
      />
    </label>
  );
}

function SpectralMechanics({ kind, values, onChange }: Props) {
  const keys = spectralFieldsFor(values, kind);
  const enabled = values[keys.enabled] === true;
  const state = asMechanicalRecord(values[keys.equilibrium]);
  const handoff = String(state?.u0_tensor_id ?? "").toLowerCase() === PREVIOUS_RELAX;
  const update = (key: string, value?: JsonValue) => onChange(withField(values, key, value));
  const field = (key: string, label: string, placeholder?: string) => (
    <Entry key={key} label={label} value={state?.[key]} placeholder={placeholder}
      onChange={(value) => update(keys.equilibrium, withField(state ?? {}, key, value))} />
  );
  return (
    <>
      <div className="flex items-center justify-between gap-3">
        <span>Include mechanical modes</span>
        <Switch aria-label="Include mechanical modes" checked={enabled} onCheckedChange={(checked) => {
          const next = { ...values, [keys.enabled]: checked };
          if (!checked) {
            delete next[keys.damping];
            delete next[keys.equilibrium];
          }
          onChange(next);
        }} />
      </div>
      {enabled && (
        <>
          <Choice label="Mechanical damping" value={String(values[keys.damping] ?? "inherit")}
            options={{ inherit: "Study default", ignore: "Ignore", include: "Include" }}
            onChange={(v) => update(keys.damping, v === "inherit" ? null : v)} />
          <p className="text-fm-muted">Controls elastic losses independently of magnetic damping.</p>
          <Choice label="Elastic equilibrium" value={state ? handoff ? "relax" : "file" : "inherit"}
            options={{ inherit: "Use problem state", relax: "Previous quasistatic Relax", file: "Displacement file" }}
            onChange={(v) => update(keys.equilibrium, v === "inherit" ? null
              : { u0_tensor_id: v === "relax" ? PREVIOUS_RELAX : "" })} />
          {!state && kind === "eigenmodes" && (
            <p className="text-fm-muted">Coupled eigenmodes require a certified equilibrium. Select a source if the problem has none.</p>
          )}
          {handoff && <p className="text-fm-muted">The solver measures the residual of the preceding Relax stage.</p>}
          {state && !handoff && (
            <>
              {field("u0_tensor_id", "Displacement file u₀ (m)")}
              {field("elastic_residual_norm", "Measured elastic residual", "0 to 1e-10")}
            </>
          )}
          {state && (
            <>
              {field("eps0_tensor_id", "Strain tensor ε₀ (optional)")}
              {field("u0_sha256", "Displacement SHA-256 (optional)", "64 hexadecimal digits")}
            </>
          )}
          <p className="text-fm-muted">Turning off mechanical modes clears this stage’s equilibrium and damping overrides.</p>
        </>
      )}
    </>
  );
}

const schemes: Record<string, string> = {
  verlet: "Verlet · FDM", imex_z: "IMEX along z · FDM", implicit_hht: "Implicit HHT · FDM",
  central_difference: "Central difference · FEM", generalized_alpha: "Generalized α · FEM",
};

function TimeMechanics({ kind, backend, values, onChange }: Props) {
  const mode = mechanicsMode(values);
  const read = (key: string) => readMechanicalSetting(values, key);
  const dynamic = mode === "elastodynamics";
  const scheme = String(read("mechanical_scheme") ?? "auto");
  const solver = String(read("mechanical_solver") ?? "auto");
  const explicit = dynamic && (scheme === "verlet" || scheme === "central_difference");
  const kinematics = String(read("kinematics") ?? "inherit");
  const update = (key: string, value: JsonValue) => onChange(editMechanicalSetting(values, key, value));
  const field = (key: string, label: string, placeholder?: string) => (
    <Entry key={key} label={label} placeholder={placeholder} value={read(key)}
      onChange={(text) => update(key, text.trim() ? text : null)} />
  );
  const supported = backend === "fdm" ? FDM_SCHEMES : backend === "fem" ? FEM_SCHEMES : Object.keys(schemes);
  return (
    <>
      <Choice label="Mechanical model" value={mode} options={{
        inherit: "Study default", none: "Off", prescribed_strain: "Prescribed strain",
        quasistatic: "Quasistatic elasticity", ...(kind === "run" ? { elastodynamics: "Elastodynamics" } : {}),
      }} onChange={(v) => {
        if (v === mode) return;
        const next: JsonObject = { ...values, mechanics: v === "inherit" ? null : v };
        if (v !== "elastodynamics") {
          if (read("mechanical_dt") != null) next.mechanical_dt = null;
          if (read("mechanical_scheme") != null) next.mechanical_scheme = "auto";
        }
        if (v !== "quasistatic" && read("elastic_rtol") != null) next.elastic_rtol = null;
        if (v === "none" || v === "prescribed_strain") {
          if (read("mechanical_solver") != null) next.mechanical_solver = "auto";
          for (const key of ["kinematics", ...newtonKeys]) if (read(key) != null) next[key] = null;
        } else {
          for (const key of ["kinematics", "mechanical_solver", ...newtonKeys]) {
            if (read(key) != null) next[key] = read(key)!;
          }
        }
        onChange(next);
      }} />
      {mode === "prescribed_strain" && <p className="text-fm-muted">Uses the prescribed engineering strain load. No elastic displacement is solved.</p>}
      {dynamic && (
        <>
          <Choice label="Time integration" value={scheme}
            options={{ auto: "Automatic", ...Object.fromEntries(supported.map((id) => [id, schemes[id]])) }}
            onChange={(v) => {
              let next = editMechanicalSetting(values, "mechanical_scheme", v);
              if (v === "verlet" || v === "central_difference") {
                next = editMechanicalSetting(next, "mechanical_solver", "auto");
              }
              onChange(next);
            }} />
          {field("mechanical_dt", "Mechanical time step (s)", "Automatic, or e.g. 25 fs")}
          <p className="text-fm-muted">The elastic time step is separate from the magnetic step. Explicit schemes must satisfy the elastic stability limit.</p>
        </>
      )}
      {mode === "quasistatic" && field("elastic_rtol", "Elastic relative tolerance", "1e-10")}
      {(mode === "quasistatic" || dynamic || mode === "inherit") && (
        <>
          {(!explicit || solver !== "auto") && (
            <Choice label="Mechanical linear solver" value={solver}
              options={{ auto: "Automatic", direct: "Direct", iterative: "Iterative" }}
              onChange={(v) => update("mechanical_solver", v)} />
          )}
          <Choice label="Strain measure" value={kinematics}
            options={{ inherit: "From material", small_strain: "Small strain", green_lagrange: "Green–Lagrange" }}
            onChange={(v) => {
              let next = editMechanicalSetting(values, "kinematics", v === "inherit" ? null : v);
              if (v === "small_strain") {
                for (const key of newtonKeys) {
                  if (read(key) != null) next = editMechanicalSetting(next, key, null);
                }
              }
              onChange(next);
            }} />
          {(kinematics === "green_lagrange" || (kinematics === "inherit" &&
            newtonKeys.some((key) => read(key) != null))) && (
            <>
              <p className="text-fm-muted">Finite strain requires double precision. FEM supports this model for elasticity without magnetostriction.</p>
              {field("newton_max_iterations", "Maximum Newton iterations")}
              {field("newton_rtol", "Newton relative tolerance")}
              {field("newton_atol", "Newton absolute tolerance")}
              {field("load_steps", "Load increments")}
            </>
          )}
        </>
      )}
    </>
  );
}

export function StageMechanicsEditor(props: Props) {
  return (
    <div className="grid min-w-0 gap-3 text-xs">
      {props.kind === "run" || props.kind === "relax"
        ? <TimeMechanics {...props} /> : <SpectralMechanics {...props} />}
    </div>
  );
}

export function stageMechanicsSection<T extends Fields>(
  kind: MechanicalStage,
  backend?: string,
): InspectorSectionSpec<T> {
  const spectral = kind === "eigenmodes" || kind === "frequency_response";
  return {
    id: "mechanics", title: "Mechanics", icon: Waves, modeTabId: "setup", defaultOpen: false,
    summary: ({ preservedMechanics: values = {} }) => spectral
      ? values[spectralFieldsFor(values, kind).enabled] === true ? "Coupled" : "Off"
      : ({ inherit: "Study default", none: "Off", prescribed_strain: "Prescribed strain",
          quasistatic: "Quasistatic", elastodynamics: "Elastodynamics" } as Record<string, string>)[mechanicsMode(values)] ?? "Imported",
    rows: [{
      type: "custom", wide: true, label: "Mechanics",
      render: (ctx) => <StageMechanicsEditor kind={kind} backend={backend} values={ctx.draft.preservedMechanics ?? {}}
        onChange={(next) => ctx.setField("preservedMechanics", next)} />,
    }],
  };
}
