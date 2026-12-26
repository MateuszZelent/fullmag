"use client";

import { useState } from "react";

import { useObjectMeshPolicyResource } from "@/kernel/resources/geometryLifecycleResources";
import { readLocalMeshRules, validateLocalMeshFields } from "@/shared/domain/mesh/localRules";
import { woodpilePenetrationSeries } from "@/shared/domain/mesh/woodpileSeries";
import {
  DEFAULT_WOODPILE, validateWoodpile, withWoodpilePenetration,
  woodpileMetrics, woodpileShellPreset, type WoodpileParams,
} from "@/shared/domain/geometry/woodpile";
import { Button } from "@/shared/ui/Button";
import { Input } from "@/shared/ui/Input";
import { NumericDraftInput } from "@/shared/ui/NumericDraftInput";

const dimensions = [
  ["layers", "Layers"], ["rods_per_layer", "Rods per layer"],
  ["length", "Total length"], ["pitch", "In-plane pitch"],
  ["radius", "Horizontal radius"], ["half_height", "Half-height"],
  ["axis_spacing", "Axis spacing"], ["penetration", "Penetration"],
  ["shell_thickness", "Shell thickness"], ["stagger", "Lateral stagger"],
] as const;

const format = (n: number) => Number(n.toPrecision(6)).toLocaleString("en-US", { maximumSignificantDigits: 6 });

type WoodpileFieldProps = {
  objectId?: string;
  value: WoodpileParams;
  onChange: (p: WoodpileParams) => void;
  onOpenRules?: () => void;
};

export function WoodpileFields({ value, objectId, onChange, onOpenRules }: WoodpileFieldProps) {
  const [seriesOpen, setSeriesOpen] = useState(false);
  const m = woodpileMetrics(value);
  const error = validateWoodpile(value);
  return (
    <div className="min-w-0 space-y-3" data-slot="woodpile-geometry">
      <div role="group" aria-label="Geometry presets" className="flex flex-wrap gap-1">
        <Button type="button" size="sm" onClick={() => onChange({ ...DEFAULT_WOODPILE })}>
          Solid 3 × 3
        </Button>
        {[2, 4, 8].map((layers) => (
          <Button type="button" size="sm" key={layers} onClick={() => onChange(woodpileShellPreset(layers))}>
            Shell · {layers} layers
          </Button>
        ))}
      </div>
      <p className="text-xs text-fm-muted">
        Shell presets reconstruct three rods per layer with a 30 nm wall. Assign material separately.
      </p>
      <div className="grid min-w-0 grid-cols-2 gap-2">
        {dimensions.map(([key, label]) => {
          const count = key === "layers" || key === "rods_per_layer";
          const unit = count ? 1 : 1e-9;
          const current = key === "penetration" ? m.penetration : value[key];
          return (
            <label key={key} className="min-w-0 space-y-1">
              <span>{label}{count ? "" : " (nm)"}</span>
              <NumericDraftInput
                aria-label={label + (count ? "" : " (nm)")}
                value={Number((current / unit).toPrecision(12))}
                onCommit={(next) => {
                  if (next === null) return;
                  onChange(key === "penetration"
                    ? withWoodpilePenetration(value, next * unit)
                    : { ...value, [key]: next * unit });
                }}
              />
            </label>
          );
        })}
      </div>
      <p className="text-xs text-fm-muted">
        Negative penetration opens a gap. Zero shell thickness fills the rods.
      </p>
      <div role="group" aria-label="Domain ownership" className="flex flex-wrap gap-1">
        {(["union", "partition", "separate"] as const).map((mode) => (
          <Button key={mode} type="button" size="sm" aria-pressed={value.mode === mode}
            variant={value.mode === mode ? "secondary" : "ghost"}
            onClick={() => onChange({ ...value, mode })}>
            {mode[0].toUpperCase() + mode.slice(1)}
          </Button>
        ))}
      </div>
      <div className="space-y-1 text-xs tabular-nums" role="status">
        {value.layers > 1 && <p>Contact · {m.state}</p>}
        {!error && <>
          <p>{m.rods} rods · {m.crossings} crossings</p>
          {value.layers > 1 && <>
            <p>Vertical period · {format(m.verticalPeriod * 1e9)} nm per four layers</p>
            <p>Outer overlap at midplane · {format(m.width * 1e9)} nm wide · {format(m.area * 1e18)} nm²</p>
          </>}
        </>}
      </div>
      {value.layers > 1 && <>
        <Button type="button" size="sm" aria-expanded={seriesOpen} onClick={() => setSeriesOpen(!seriesOpen)}>
          Penetration series
        </Button>
        {seriesOpen && <PenetrationSeries value={value} objectId={objectId} onChange={onChange} />}
      </>}
      {onOpenRules && (
        <Button type="button" size="sm" onClick={onOpenRules}>Open local mesh rules</Button>
      )}
    </div>
  );
}

function PenetrationSeries({ value, objectId, onChange }: WoodpileFieldProps) {
  const [text, setText] = useState("-1 0 0.5 1 2 4");
  const policy = useObjectMeshPolicyResource(objectId, { enabled: !!objectId });
  const ready = !objectId || (policy.status === "ready" && policy.data?.object_id === objectId);
  const fields = objectId && ready ? policy.data?.config?.size_fields : undefined;
  const error = validateLocalMeshFields(fields, objectId);
  const rules = error ? [] : readLocalMeshRules(fields);
  const rulesKnown = ready && !error;
  const parts = text.trim().split(/\s+/);
  const depths = parts.map((part) => Number(part) * 1e-9);
  const invalid = !text.trim() || depths.length > 100 || depths.some((depth, i) => !Number.isFinite(depth) ||
    !/^[+-]?(?:\d+\.?\d*|\.\d+)(?:[eE][+-]?\d+)?$/.test(parts[i]));
  const current = woodpileMetrics(value).penetration;
  const [active, ...rows] = woodpilePenetrationSeries(value, invalid ? [current] : [current, ...depths], rules);
  const names = new Map(rules.map((rule) => [rule.id, rule.name]));
  const labels = (ids: string[]) => ids.map((id) => names.get(id) ?? id).join(", ");
  return (
    <section aria-label="Penetration series" className="space-y-2 text-xs">
      <label className="block space-y-1">
        <span>Penetrations (nm) · separate with spaces</span>
        <Input value={text} onChange={(e) => setText(e.target.value)} aria-invalid={invalid} />
      </label>
      {invalid && <p role="alert">Enter 1 to 100 finite depths in nm.</p>}
      <p>Each row changes the axis spacing and the four-layer period. Check mesh convergence at each depth.</p>
      {!rulesKnown && <p role="status">{error ?? (policy.status === "error"
        ? "Saved rules unavailable." : "Reading saved rules…")}</p>}
      {active.rebind_rule_ids.length > 0 && <p role="status">Rebind · {labels(active.rebind_rule_ids)}</p>}
      {active.missing_rule_ids.length > 0 && <p role="status">Missing target · {labels(active.missing_rule_ids)}</p>}
      {!invalid && <div className="max-h-72 overflow-auto">
        <table className="w-full text-right tabular-nums">
          <caption className="pb-1 text-left">Outer overlaps / adjacent pairs · area per pair</caption>
          <thead><tr>
            <th scope="col" className="text-left">Depth (nm)</th>
            <th scope="col">Contact</th><th scope="col">Pairs</th><th scope="col">nm²</th>
          </tr></thead>
          <tbody>{rows.map((row, i) => {
            const nm = format(row.penetration_m * 1e9);
            const hits = Object.entries(row.rule_hits);
            const validSpacing = row.axis_spacing_m > 0 && (value.layers <= 2 || row.axis_spacing_m > value.half_height);
            return (
              <tr key={i} className="border-b border-fm-border align-top">
                <td className="py-1 text-left">
                  <Button type="button" size="sm" disabled={!row.valid}
                    variant={Math.abs(row.axis_spacing_m - value.axis_spacing) <= value.axis_spacing * 1e-14 ? "secondary" : "ghost"}
                    aria-label={"Use penetration " + nm + " nm"}
                    onClick={() => onChange(withWoodpilePenetration(value, row.penetration_m))}>
                    {nm}
                  </Button>
                </td>
                <td className="py-1">
                  {validSpacing ? row.state : "Invalid"}
                  {row.reason && <p className="max-w-32 text-left text-fm-muted">{row.reason}</p>}
                  {hits.length > 0 && <details>
                    <summary className="cursor-pointer">Rule hits</summary>
                    {hits.map(([id, n]) => <p key={id} className="max-w-32 break-words">
                      {names.get(id)} · {row.missing_rule_ids.includes(id) ? "missing" :
                        row.rebind_rule_ids.includes(id) ? "rebind" : n}
                    </p>)}
                  </details>}
                </td>
                <td className="py-1">{validSpacing ? row.overlaps + "/" + row.crossings : "—"}</td>
                <td className="py-1">{validSpacing ? format(row.area_m2 * 1e18) : "—"}</td>
              </tr>
            );
          })}</tbody>
        </table>
      </div>}
      <p className="text-fm-muted">Select a depth to edit the geometry draft. Changing contact keeps saved rules for reassignment.</p>
    </section>
  );
}
