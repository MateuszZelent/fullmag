"use client";

import { useMemo, useState } from "react";

import type { SceneResource } from "@/kernel/api/apiTypes";
import type { LocalMeshRule } from "@/shared/domain/mesh/localRules";
import { materialGroups, materialPairRules, MAX_MATERIAL_PAIRS } from "@/shared/domain/mesh/materialPairRules";
import { Button } from "@/shared/ui/Button";
import { Switch } from "@/shared/ui/Switch";

import { ChoiceField, Scalar } from "./LocalRuleInputs";

export function MaterialPairPicker({ objects, objectId, initialSize, onAdd }: {
  objects: NonNullable<SceneResource["objects"]>;
  objectId: string;
  initialSize: number;
  onAdd: (rules: LocalMeshRule[]) => void;
}) {
  const groups = useMemo(() => materialGroups(objects), [objects]);
  const [chosen, setChosen] = useState<string | null>(null);
  const [exclude, setExclude] = useState<string[]>([]);
  const [size, setSize] = useState<number | undefined>(undefined);
  const [error, setError] = useState<string | null>(null);
  const own = objects.find((o) => o.id === objectId && o.role === "magnet")?.material_ref;
  if (!own || !groups.has(own) || groups.size < 2) return null;
  const choices = [...groups.keys()].filter((id) => id !== own);
  const other = chosen ?? choices[0];
  const a = groups.get(own) ?? [];
  const b = groups.get(other) ?? [];
  const omitted = new Set(exclude);
  const count = a.filter((o) => !omitted.has(o.id)).length * b.filter((o) => !omitted.has(o.id)).length;
  const hmax = size ?? initialSize;
  function add() {
    try {
      onAdd(materialPairRules({ objects, objectId, otherMaterial: other, hmax, exclude }));
      setError(null);
    } catch (e) {
      setError(e instanceof Error ? e.message : "Check the selected object pairs.");
    }
  }
  return (
    <details className="space-y-2">
      <summary className="cursor-pointer">Material interfaces</summary>
      <p>First material · {own}</p>
      <ChoiceField label="Second material" value={other} options={choices.map((key) => [key, key])}
        onChange={(v) => { setChosen(v); setExclude([]); setError(null); }} />
      <Scalar label="Interface max size" value={hmax} update={setSize} />
      <fieldset className="max-h-40 space-y-1 overflow-y-auto">
        <legend>Included objects</legend>
        {[...a, ...b].map((o) => (
          <label key={o.id} className="flex items-center gap-2">
            <Switch checked={!omitted.has(o.id)} onCheckedChange={(on) => {
              setExclude((current) => on ? current.filter((id) => id !== o.id) : [...current, o.id]);
            }} />
            <span className="break-all">{o.name || o.id} · {o.material_ref} · {o.id}</span>
          </label>
        ))}
      </fieldset>
      <p className="text-fm-muted">
        Uses current whole-object assignments. Build skips pairs without shared faces.
        Repeat the selection after material changes. Internal grains need separate regions.
      </p>
      {count === 0 && <p>Include at least one object of each material.</p>}
      {count > MAX_MATERIAL_PAIRS && <p>Exclude objects to stay within {MAX_MATERIAL_PAIRS} pairs.</p>}
      {error && <p role="alert">{error}</p>}
      <Button type="button" size="sm" onClick={add} disabled={!count || count > MAX_MATERIAL_PAIRS || !(hmax > 0)}>
        Add {count} interface {count === 1 ? "rule" : "rules"}
      </Button>
    </details>
  );
}
