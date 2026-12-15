"use client";

import type { JsonObject, JsonValue } from "@/kernel/api/apiTypes";
import { useEditableRowKeys } from "@/shared/utils/useEditableRowKeys";
import { Button } from "@/shared/ui/Button";
import { NumericDraftInput } from "@/shared/ui/NumericDraftInput";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/shared/ui/Select";
import {
  buildAddMechanicalLoadMergePatch,
  buildDeleteMechanicalLoadMergePatch,
  buildUpdateMechanicalLoadMergePatch,
  defaultMechanicalLoad,
  MECHANICAL_LOAD_KIND_LABELS,
  MECHANICAL_LOAD_KINDS,
  parseMechanicalLoad,
  type MechanicalLoadIR,
  type MechanicalLoadKind,
} from "@/shared/domain/physics/mechanicalLoadAuthoring";

type MechanicalLoadPatchHandler = (mergePatch: JsonObject, description: string) => void;

interface MechanicalLoadFields {
  readonly labels: readonly string[];
  readonly componentKeys: readonly string[];
  readonly unit: string;
  readonly values: readonly number[];
}

function rawRecord(value: JsonValue): JsonObject | null {
  return value !== null && typeof value === "object" && !Array.isArray(value)
    ? value as JsonObject
    : null;
}

function fieldsForLoad(load: MechanicalLoadIR): MechanicalLoadFields {
  switch (load.kind) {
    case "body_force":
      return {
        labels: ["fₓ", "fᵧ", "f_z"],
        componentKeys: ["x", "y", "z"],
        unit: "N/m³",
        values: load.f,
      };
    case "prescribed_strain":
      return {
        labels: ["εₓₓ", "εᵧᵧ", "εzz", "2 εyz", "2 εxz", "2 εxy"],
        componentKeys: ["xx", "yy", "zz", "2yz", "2xz", "2xy"],
        unit: "1",
        values: load.strain,
      };
    case "prescribed_stress":
      return {
        labels: ["σₓₓ", "σᵧᵧ", "σzz", "σyz", "σxz", "σxy"],
        componentKeys: ["xx", "yy", "zz", "yz", "xz", "xy"],
        unit: "Pa",
        values: load.stress,
      };
  }
}

function updateLoadComponent(load: MechanicalLoadIR, index: number, value: number): MechanicalLoadIR {
  if (load.kind === "body_force") {
    const f: [number, number, number] = [load.f[0], load.f[1], load.f[2]];
    f[index] = value;
    return { ...load, f };
  }
  if (load.kind === "prescribed_strain") {
    const strain: [number, number, number, number, number, number] = [
      load.strain[0], load.strain[1], load.strain[2], load.strain[3], load.strain[4], load.strain[5],
    ];
    strain[index] = value;
    return { ...load, strain };
  }
  const stress: [number, number, number, number, number, number] = [
    load.stress[0], load.stress[1], load.stress[2], load.stress[3], load.stress[4], load.stress[5],
  ];
  stress[index] = value;
  return { ...load, stress };
}

function isMechanicalLoadKind(value: string): value is MechanicalLoadKind {
  return (MECHANICAL_LOAD_KINDS as readonly string[]).includes(value);
}

function MechanicalLoadFieldsEditor({
  load,
  loadIndex,
  onChange,
}: {
  load: MechanicalLoadIR;
  loadIndex: number;
  onChange: (next: MechanicalLoadIR) => void;
}) {
  const fields = fieldsForLoad(load);
  return (
    <div className="grid grid-cols-3 gap-2">
      {fields.values.map((value, index) => {
        const key = fields.componentKeys[index]!;
        const label = fields.labels[index]!;
        return (
          <label key={key} className="flex min-w-0 flex-col gap-1 text-[var(--fm-text-muted)]">
            <span>{label} [{fields.unit}]</span>
            <NumericDraftInput
              aria-label={`Mechanical load ${loadIndex + 1} ${key}`}
              value={value}
              onCommit={(next) => next !== null && onChange(updateLoadComponent(load, index, next))}
            />
          </label>
        );
      })}
    </div>
  );
}

function MechanicalLoadRow({
  rawLoad,
  loads,
  index,
  onPatch,
  onRemove,
}: {
  rawLoad: JsonValue;
  onRemove: () => void;
  loads: readonly JsonValue[];
  index: number;
  onPatch: MechanicalLoadPatchHandler;
}) {
  const load = parseMechanicalLoad(rawLoad);
  const record = rawRecord(rawLoad);
  const rawKind = typeof record?.kind === "string" ? record.kind : "unknown";
  const selectValue = load?.kind ?? "unsupported";
  const description = load
    ? MECHANICAL_LOAD_KIND_LABELS[load.kind]
    : `Unsupported or malformed load (${rawKind})`;

  return (
    <div className="flex flex-col gap-2 rounded-md border border-[var(--fm-border)] bg-[var(--fm-surface-2)] p-2.5"
      data-testid={`mechanical-load-${index}`}>
      <div className="flex flex-wrap items-end justify-between gap-2">
        <div className="grid min-w-52 flex-1 gap-1 text-xs">
          <span className="text-[var(--fm-text-muted)]">Uniform load {index + 1}</span>
          <Select value={selectValue} onValueChange={(next) => {
            if (!isMechanicalLoadKind(next)) return;
            onPatch(
              buildUpdateMechanicalLoadMergePatch(loads, index, defaultMechanicalLoad(next)),
              `Change uniform load ${index + 1} kind`,
            );
          }}>
            <SelectTrigger aria-label={`Mechanical load ${index + 1} kind`}><SelectValue /></SelectTrigger>
            <SelectContent>
              {!load && <SelectItem value="unsupported" disabled>{description}</SelectItem>}
              {MECHANICAL_LOAD_KINDS.map((kind) => (
                <SelectItem key={kind} value={kind}>{MECHANICAL_LOAD_KIND_LABELS[kind]}</SelectItem>
              ))}
            </SelectContent>
          </Select>
        </div>
        <Button size="sm" type="button" variant="ghost"
          aria-label={`Remove mechanical load ${index + 1}`}
          onClick={onRemove}>
          Remove
        </Button>
      </div>
      {load ? (
        <MechanicalLoadFieldsEditor
          load={load}
          loadIndex={index}
          onChange={(next) => onPatch(
            buildUpdateMechanicalLoadMergePatch(loads, index, next),
            `Edit uniform load ${index + 1}`,
          )}
        />
      ) : (
        <p className="text-xs text-[var(--fm-text-warning)]" role="status">
          This entry is preserved unchanged. Choose a supported kind to replace it, or remove it explicitly.
        </p>
      )}
    </div>
  );
}

export function MechanicalLoadsSection({
  loads,
  onPatch,
}: {
  loads: readonly JsonValue[];
  onPatch: MechanicalLoadPatchHandler;
}) {
  const rowKeys = useEditableRowKeys(loads.map((load) => String(rawRecord(load)?.kind ?? "unknown")));
  return (
    <div className="flex flex-col gap-3" data-testid="mechanical-loads-section">
      <div className="flex flex-col gap-1 text-xs text-[var(--fm-text-muted)]">
        <p>
          Loads are spatially uniform and expressed in the global coordinate frame. They apply to all mechanical domains.
        </p>
        <p>
          Body force f acts per unit volume (N/m³) and requires a solved mechanical model. Prescribed stress supplies a global stress tensor. With Green–Lagrange kinematics this is PK2 and requires FDM.
          Prescribed strain is used only with One-way / Prescribed strain mechanics. One-way FEM requires one strain tensor and a single cubic coupling. One-way FDM with elasticity modules also converts stress into strain.
        </p>
        <p>
          Prescribed strain order is [xx, yy, zz, 2yz, 2xz, 2xy] (dimensionless engineering shear components).
          Prescribed stress order is [xx, yy, zz, yz, xz, xy] in Pa.
        </p>
      </div>
      {loads.length === 0 ? (
        <p className="text-xs text-[var(--fm-text-muted)]">No uniform mechanical loads are configured.</p>
      ) : (
        <div className="flex flex-col gap-2">
          {loads.map((rawLoad, index) => (
            <MechanicalLoadRow key={rowKeys.keys[index]} rawLoad={rawLoad}
              loads={loads} index={index} onPatch={onPatch}
              onRemove={() => {
                rowKeys.remove(index);
                onPatch(buildDeleteMechanicalLoadMergePatch(loads, index), `Remove uniform load ${index + 1}`);
              }} />
          ))}
        </div>
      )}
      <div className="flex flex-wrap gap-2">
        {MECHANICAL_LOAD_KINDS.map((kind) => (
          <Button key={kind} size="sm" type="button" variant="secondary"
            aria-label={`Add ${MECHANICAL_LOAD_KIND_LABELS[kind]}`}
            onClick={() => {
              rowKeys.append(kind);
              onPatch(buildAddMechanicalLoadMergePatch(loads, kind), `Add ${kind}`);
            }}>
            Add {MECHANICAL_LOAD_KIND_LABELS[kind]}
          </Button>
        ))}
      </div>
    </div>
  );
}
