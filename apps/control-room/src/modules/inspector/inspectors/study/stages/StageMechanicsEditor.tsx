"use client";

import type { JsonObject, JsonValue } from "@/kernel/api/apiTypes";
import { Input } from "@/shared/ui/Input";
import {
  Select, SelectContent, SelectItem, SelectTrigger, SelectValue,
} from "@/shared/ui/Select";
import { Switch } from "@/shared/ui/Switch";

import {
  asMechanicalRecord, FDM_SCHEMES, MECHANICAL_MODE_LABELS, FEM_SCHEMES, mechanicsMode, PREVIOUS_RELAX,
  clearMechanicalSetting, editMechanicalSetting, newtonKeys, readMechanicalSetting, spectralFieldsFor,
  type MechanicalStage,
} from "../../../panels/stageMechanics";

type Props = {
  kind: MechanicalStage;
  backend?: string;
  values: JsonObject;
  onChange: (next: JsonObject) => void;
};
type ChoiceProps = {
  label: string;
  value: string;
  options: Record<string, string>;
  onChange: (next: string) => void;
};
type EntryProps = {
  label: string;
  value: JsonValue | undefined;
  onChange: (value: string) => void;
  placeholder?: string;
  min?: number;
  max?: number;
  step?: number | "any";
};
type SpectralFieldKeys = ReturnType<typeof spectralFieldsFor>;

const schemes: Record<string, string> = {
  verlet: "Verlet · FDM", imex_z: "IMEX along z · FDM", implicit_hht: "Implicit HHT · FDM",
  central_difference: "Central difference · FEM", generalized_alpha: "Generalized α · FEM",
};
const SPECTRAL_DAMPING_OPTIONS = {
  inherit: "Study default",
  ignore: "Ignore",
  include: "Include",
};
const SOLVER_OPTIONS = { auto: "Automatic", direct: "Direct", iterative: "Iterative" };
const KINEMATICS_OPTIONS = {
  inherit: "From material",
  small_strain: "Small strain",
  green_lagrange: "Green–Lagrange",
};

function withField(values: JsonObject, key: string, value: JsonValue | undefined): JsonObject {
  const next = { ...values };
  if (value === undefined || value === "") delete next[key];
  else next[key] = value;
  return next;
}

function updateSpectralField(
  values: JsonObject,
  onChange: Props["onChange"],
  key: string,
  value: JsonValue | undefined,
) {
  onChange(withField(values, key, value));
}

function toggleSpectralMechanics(values: JsonObject, keys: SpectralFieldKeys, enabled: boolean): JsonObject {
  const next = { ...values, [keys.enabled]: enabled };
  if (!enabled) {
    delete next[keys.damping];
    delete next[keys.equilibrium];
  }
  return next;
}

function updateSpectralEquilibrium(
  values: JsonObject,
  equilibriumKey: string,
  equilibrium: JsonObject,
  fieldKey: string,
  value: string,
): JsonObject {
  return withField(values, equilibriumKey, withField(equilibrium, fieldKey, value));
}

function selectSpectralEquilibrium(values: JsonObject, equilibriumKey: string, selection: string): JsonObject {
  return withField(values, equilibriumKey, selection === "inherit"
    ? null
    : { u0_tensor_id: selection === "relax" ? PREVIOUS_RELAX : "" });
}

function updateMechanicalText(
  values: JsonObject,
  onChange: Props["onChange"],
  key: string,
  text: string,
) {
  onChange(editMechanicalSetting(values, key, text.trim() ? text : null));
}

function updateOptionalMechanicalText(
  values: JsonObject,
  onChange: Props["onChange"],
  key: string,
  text: string,
) {
  onChange(text.trim()
    ? editMechanicalSetting(values, key, text)
    : clearMechanicalSetting(values, key));
}

function changeMechanicalMode(values: JsonObject, nextMode: string): JsonObject {
  const nested = asMechanicalRecord(values.mechanics);
  let next: JsonObject = { ...values };
  if (nextMode === "inherit") {
    next.mechanics = null;
    for (const key of [
      "mechanical_dt", "mechanical_layout", "rho_inf", "mechanical_scheme", "mechanical_solver",
      "elastic_rtol", "kinematics", ...newtonKeys, "max_picard_iterations",
    ]) {
      const current = readMechanicalSetting(values, key);
      if (current !== undefined) next[key] = current;
    }
  } else if (nested) {
    next.mechanics = {
      ...nested,
      kind: nextMode === "quasistatic" ? "quasistatic_elasticity" : nextMode,
    };
  } else {
    next.mechanics = nextMode;
  }
  if (nextMode !== "elastodynamics") {
    for (const key of ["rho_inf", "mechanical_dt", "mechanical_scheme"]) {
      next = clearMechanicalSetting(next, key);
    }
  }
  if (nextMode !== "quasistatic") next = clearMechanicalSetting(next, "elastic_rtol");
  if (nextMode === "none" || nextMode === "prescribed_strain") {
    for (const key of ["kinematics", ...newtonKeys]) {
      next = clearMechanicalSetting(next, key);
    }
    next = clearMechanicalSetting(next, "mechanical_solver");
    next = clearMechanicalSetting(next, "mechanical_layout");
  }
  return next;
}

function changeMechanicalScheme(values: JsonObject, nextScheme: string): JsonObject {
  let next = editMechanicalSetting(values, "mechanical_scheme", nextScheme);
  if (nextScheme !== "auto" && nextScheme !== "verlet") {
    next = clearMechanicalSetting(next, "mechanical_layout");
  }
  if (nextScheme !== "auto" && nextScheme !== "generalized_alpha") {
    next = clearMechanicalSetting(next, "rho_inf");
  }
  if (nextScheme === "verlet" || nextScheme === "central_difference") {
    next = editMechanicalSetting(next, "mechanical_solver", "auto");
  }
  return next;
}

function changeMechanicalLayout(values: JsonObject, nextLayout: string): JsonObject {
  return nextLayout === "default"
    ? clearMechanicalSetting(values, "mechanical_layout")
    : editMechanicalSetting(values, "mechanical_layout", "lebedev_4grid");
}

function changeMechanicalKinematics(values: JsonObject, nextKinematics: string): JsonObject {
  let next = editMechanicalSetting(values, "kinematics", nextKinematics === "inherit" ? null : nextKinematics);
  if (nextKinematics === "green_lagrange") {
    next = clearMechanicalSetting(next, "mechanical_layout");
  }
  if (nextKinematics === "small_strain") {
    for (const key of newtonKeys) {
      if (readMechanicalSetting(values, key) != null) next = editMechanicalSetting(next, key, null);
    }
  }
  return next;
}

function supportedSchemes(backend?: string): string[] {
  if (backend === "fdm") return FDM_SCHEMES;
  if (backend === "fem") return FEM_SCHEMES;
  return Object.keys(schemes);
}

function mechanicalModeOptions(kind: MechanicalStage): Record<string, string> {
  const options = { ...MECHANICAL_MODE_LABELS };
  if (kind !== "run") delete options.elastodynamics;
  return options;
}

function hasNewtonOverrides(values: JsonObject): boolean {
  return newtonKeys.some((key) => readMechanicalSetting(values, key) != null);
}

function Choice({ label, value, options, onChange }: ChoiceProps) {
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

function Entry({ label, value, onChange, placeholder, min, max, step }: EntryProps) {
  return (
    <label className="grid gap-1">
      <span>{label}</span>
      <Input
        aria-label={label}
        autoComplete="off"
        className="font-mono"
        type={min !== undefined || max !== undefined ? "number" : undefined}
        min={min}
        max={max}
        step={step}
        placeholder={placeholder}
        value={String(value ?? "")}
        onChange={(event) => onChange(event.target.value)}
      />
    </label>
  );
}

function SpectralEquilibriumField({
  values,
  equilibriumKey,
  equilibrium,
  fieldKey,
  label,
  placeholder,
  onChange,
}: {
  values: JsonObject;
  equilibriumKey: string;
  equilibrium: JsonObject;
  fieldKey: string;
  label: string;
  placeholder?: string;
  onChange: Props["onChange"];
}) {
  return (
    <Entry label={label} value={equilibrium[fieldKey]} placeholder={placeholder}
      onChange={(value) => onChange(updateSpectralEquilibrium(
        values, equilibriumKey, equilibrium, fieldKey, value,
      ))} />
  );
}

function SpectralEquilibriumFields({
  values,
  keys,
  equilibrium,
  handoff,
  onChange,
}: {
  values: JsonObject;
  keys: SpectralFieldKeys;
  equilibrium: JsonObject | undefined;
  handoff: boolean;
  onChange: Props["onChange"];
}) {
  if (!equilibrium) return null;
  return (
    <>
      {!handoff && (
        <>
          <SpectralEquilibriumField values={values} equilibriumKey={keys.equilibrium}
            equilibrium={equilibrium} fieldKey="u0_tensor_id" label="Displacement file u₀ (m)" onChange={onChange} />
          <SpectralEquilibriumField values={values} equilibriumKey={keys.equilibrium}
            equilibrium={equilibrium} fieldKey="elastic_residual_norm" label="Measured elastic residual"
            placeholder="0 to 1e-10" onChange={onChange} />
        </>
      )}
      <SpectralEquilibriumField values={values} equilibriumKey={keys.equilibrium}
        equilibrium={equilibrium} fieldKey="eps0_tensor_id" label="Strain tensor ε₀ (optional)" onChange={onChange} />
      <SpectralEquilibriumField values={values} equilibriumKey={keys.equilibrium}
        equilibrium={equilibrium} fieldKey="u0_sha256" label="Displacement SHA-256 (optional)"
        placeholder="64 hexadecimal digits" onChange={onChange} />
    </>
  );
}

function SpectralStageSettings({ kind, values, onChange }: Props) {
  const keys = spectralFieldsFor(values, kind);
  const equilibrium = asMechanicalRecord(values[keys.equilibrium]);
  const handoff = String(equilibrium?.u0_tensor_id ?? "").toLowerCase() === PREVIOUS_RELAX;
  const damping = String(values[keys.damping] ?? "inherit");
  const equilibriumSource = !equilibrium ? "inherit" : handoff ? "relax" : "file";

  return (
    <>
      <Choice label="Mechanical damping" value={damping} options={SPECTRAL_DAMPING_OPTIONS}
        onChange={(selection) => updateSpectralField(
          values, onChange, keys.damping, selection === "inherit" ? null : selection,
        )} />
      <p className="text-fm-muted">Controls elastic losses independently of magnetic damping.</p>
      <Choice label="Elastic equilibrium" value={equilibriumSource}
        options={{ inherit: "Use problem state", relax: "Previous quasistatic Relax", file: "Displacement file" }}
        onChange={(selection) => onChange(selectSpectralEquilibrium(values, keys.equilibrium, selection))} />
      {!equilibrium && kind === "eigenmodes" && (
        <p className="text-fm-muted">Coupled eigenmodes require a certified equilibrium. Select a source if the problem has none.</p>
      )}
      {handoff && <p className="text-fm-muted">The solver measures the residual of the preceding Relax stage.</p>}
      <SpectralEquilibriumFields values={values} keys={keys} equilibrium={equilibrium}
        handoff={handoff} onChange={onChange} />
      <p className="text-fm-muted">Turning off mechanical modes clears this stage’s equilibrium and damping overrides.</p>
    </>
  );
}

function SpectralMechanics({ kind, values, onChange }: Props) {
  const keys = spectralFieldsFor(values, kind);
  const enabled = values[keys.enabled] === true;
  return (
    <>
      <div className="flex items-center justify-between gap-3">
        <span>Include mechanical modes</span>
        <Switch aria-label="Include mechanical modes" checked={enabled}
          onCheckedChange={(checked) => onChange(toggleSpectralMechanics(values, keys, checked))} />
      </div>
      {enabled && <SpectralStageSettings kind={kind} values={values} onChange={onChange} />}
    </>
  );
}

function MechanicalValueField({
  values,
  keyName,
  label,
  onChange,
  placeholder,
}: {
  values: JsonObject;
  keyName: string;
  label: string;
  onChange: Props["onChange"];
  placeholder?: string;
}) {
  return (
    <Entry label={label} placeholder={placeholder} value={readMechanicalSetting(values, keyName)}
      onChange={(text) => updateMechanicalText(values, onChange, keyName, text)} />
  );
}

function MechanicalModelField({ kind, mode, values, onChange }: {
  kind: MechanicalStage;
  mode: string;
  values: JsonObject;
  onChange: Props["onChange"];
}) {
  return (
    <Choice label="Mechanical model" value={mode} options={mechanicalModeOptions(kind)}
      onChange={(nextMode) => {
        if (nextMode !== mode) onChange(changeMechanicalMode(values, nextMode));
      }} />
  );
}

function DynamicMechanicsFields({ backend, kind, values, scheme, onChange }: {
  backend?: string;
  kind: MechanicalStage;
  values: JsonObject;
  scheme: string;
  onChange: Props["onChange"];
}) {
  const options = Object.fromEntries(supportedSchemes(backend).map((id) => [id, schemes[id]!]));
  const displayedScheme = backend === "fem" && scheme === "verlet" ? "central_difference" : scheme;
  const usesFemGeneralizedAlpha = kind === "run" && backend !== "fdm" &&
    (scheme === "auto" || scheme === "generalized_alpha") &&
    (readMechanicalSetting(values, "mechanical_layout") == null || readMechanicalSetting(values, "rho_inf") != null);
  return (
    <>
      <Choice label="Time integration" value={displayedScheme} options={{ auto: "Automatic", ...options }}
        onChange={(next) => onChange(changeMechanicalScheme(values, next))} />
      <MechanicalValueField values={values} keyName="mechanical_dt"
        label="Mechanical time step (s)" placeholder="Automatic, or e.g. 25 fs" onChange={onChange} />
      {usesFemGeneralizedAlpha && (
        <Entry label="High-frequency spectral radius ρ∞ [0–1]" value={readMechanicalSetting(values, "rho_inf")}
          min={0} max={1} step="any"
          placeholder="Backend default: 0.8"
          onChange={(text) => updateOptionalMechanicalText(values, onChange, "rho_inf", text)} />
      )}
      {usesFemGeneralizedAlpha && (
        <p className="text-fm-muted">
          {backend !== "fem" && "Setting ρ∞ requires FEM. Leave it empty for automatic selection with FDM. "}
          FEM uses Generalized-α for Automatic integration. Leave empty for the backend default 0.8.
          0 gives the strongest high-frequency numerical damping and 1 gives none. Dimensionless, range [0, 1].
        </p>
      )}
      <p className="text-fm-muted">The elastic time step is separate from the magnetic step. Explicit schemes must satisfy the elastic stability limit.</p>
    </>
  );
}

function MechanicalLayoutField({ values, onChange }: { values: JsonObject; onChange: Props["onChange"] }) {
  const stored = readMechanicalSetting(values, "mechanical_layout");
  const layout = stored === "lebedev" ? "lebedev_4grid" : String(stored ?? "default");
  return (
    <>
      <Choice label="Mechanical layout" value={layout} options={{
        default: "Backend default (no explicit layout)",
        lebedev_4grid: "Lebedev 4-grid · reference FDM CPU",
      }} onChange={(next) => onChange(changeMechanicalLayout(values, next))} />
      <p className="text-fm-muted">
        Lebedev is limited to 3D reference FDM CPU (not FDM GPU or native HPC). The planner and runner check
        compatibility. For dynamics it requires Verlet and does not support PML, elastic ABL, FDT, piezoelectricity,
        or traction. Use with small-strain mechanics.
      </p>
    </>
  );
}

function NewtonMechanicsFields({ values, onChange }: { values: JsonObject; onChange: Props["onChange"] }) {
  return (
    <>
      <MechanicalValueField values={values} keyName="newton_max_iterations"
        label="Maximum Newton iterations" onChange={onChange} />
      <MechanicalValueField values={values} keyName="newton_rtol"
        label="Newton relative tolerance" onChange={onChange} />
      <MechanicalValueField values={values} keyName="newton_atol"
        label="Newton absolute tolerance" placeholder="Default 1e-12" onChange={onChange} />
      <p className="text-fm-muted">
        FEM checks the free force residual in N. FDM scales the cutoff by the smallest cell face area
        in m² (in-plane cell area for plane stress), capped at 1. Set 0 to use the relative tolerance
        unless the residual vanishes exactly.
      </p>
      <MechanicalValueField values={values} keyName="load_steps"
        label="Load increments" onChange={onChange} />
    </>
  );
}

function MechanicalSolverAndKinematics({ backend, values, mode, dynamic, onChange }: {
  backend?: string;
  values: JsonObject;
  mode: string;
  dynamic: boolean;
  onChange: Props["onChange"];
}) {
  const scheme = String(readMechanicalSetting(values, "mechanical_scheme") ?? "auto");
  const solver = String(readMechanicalSetting(values, "mechanical_solver") ?? "auto");
  const kinematics = String(readMechanicalSetting(values, "kinematics") ?? "inherit");
  const explicit = dynamic && (scheme === "verlet" || scheme === "central_difference");
  const visible = mode === "quasistatic" || dynamic || mode === "inherit";
  const showNewton = kinematics === "green_lagrange"
    || (kinematics === "inherit" && hasNewtonOverrides(values));
  if (!visible) return null;

  return (
    <>
      {(!explicit || solver !== "auto") && (
        <Choice label="Mechanical linear solver" value={solver} options={SOLVER_OPTIONS}
          onChange={(next) => onChange(editMechanicalSetting(values, "mechanical_solver", next))} />
      )}
      <Choice label="Strain measure" value={kinematics} options={KINEMATICS_OPTIONS}
        onChange={(next) => onChange(changeMechanicalKinematics(values, next))} />
      {showNewton && (
        <>
          <p className="text-fm-muted">
            Green–Lagrange finite-strain mechanics requires double precision.
            {backend === "fem" && " FEM does not support magnetoelastic coupling with this kinematics."}
          </p>
          <NewtonMechanicsFields values={values} onChange={onChange} />
        </>
      )}
    </>
  );
}

function TimeMechanics({ kind, backend, values, onChange }: Props) {
  const mode = mechanicsMode(values);
  const dynamic = mode === "elastodynamics";
  const scheme = String(readMechanicalSetting(values, "mechanical_scheme") ?? "auto");
  const allowLayout = backend !== "fem" && (mode === "quasistatic" || dynamic || mode === "inherit")
    && readMechanicalSetting(values, "kinematics") !== "green_lagrange"
    && readMechanicalSetting(values, "rho_inf") == null && (!dynamic || scheme === "auto" || scheme === "verlet");
  return (
    <>
      <MechanicalModelField kind={kind} mode={mode} values={values} onChange={onChange} />
      {(allowLayout || readMechanicalSetting(values, "mechanical_layout") != null) && (
        <MechanicalLayoutField values={values} onChange={onChange} />
      )}
      {mode === "prescribed_strain" && (
        <p className="text-fm-muted">Uses the prescribed engineering strain load. No elastic displacement is solved.</p>
      )}
      {dynamic && (
        <DynamicMechanicsFields backend={backend} kind={kind} values={values} scheme={scheme} onChange={onChange} />
      )}
      {mode === "quasistatic" && (
        <MechanicalValueField values={values} keyName="elastic_rtol"
          label="Elastic relative tolerance" placeholder="1e-10" onChange={onChange} />
      )}
      <MechanicalSolverAndKinematics backend={backend} values={values} mode={mode} dynamic={dynamic} onChange={onChange} />
    </>
  );
}

export function StageMechanicsEditor(props: Props) {
  const timeStage = props.kind === "run" || props.kind === "relax";
  return (
    <div className="grid min-w-0 gap-3 text-xs">
      {timeStage
        ? <TimeMechanics {...props} />
        : <SpectralMechanics {...props} />}
    </div>
  );
}
