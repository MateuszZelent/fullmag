"use client";

import { Copy, Redo2, Trash2, Undo2 } from "lucide-react";
import { useEffect, useEffectEvent, useMemo, useRef, useState } from "react";

import { cadLevels, defaultCadTarget, type CadCatalog } from "@/shared/domain/mesh/cadSelection";
import { woodpileMetrics } from "@/shared/domain/geometry/woodpile";
import { localRuleSummary, minimumSizeConflict } from "@/shared/domain/mesh/localRulePreview";
import type { SceneResource } from "@/kernel/api/apiTypes";
import { useKernel } from "@/kernel/KernelContext";
import {
  editLocalMeshRule, manualBoxGeometry, migrateManualBoxes, ownerWoodpile, readLocalMeshRules,
  validateLocalMeshFields, type LocalMeshEdit,
} from "@/shared/domain/mesh/localRules";
import { Button } from "@/shared/ui/Button";

import { CadRuleEditor } from "./CadRuleEditor";
import { LocalRuleInputs } from "./LocalRuleInputs";
import { MaterialPairPicker } from "./MaterialPairPicker";

type Snapshot = { text: string; custom: boolean; selected: string | null };
type History = { past: Snapshot[]; current: Snapshot; future: Snapshot[] };

function readConfig(text: string): { config: Record<string, unknown>; fields: unknown[] } | null {
  try {
    const config = JSON.parse(text || "{}");
    if (!config || typeof config !== "object" || Array.isArray(config)) return null;
    const fields = config.size_fields ?? [];
    return Array.isArray(fields) ? { config, fields } : null;
  } catch {
    return null;
  }
}

/** Only configText is staged by the Inspector. History remains private to this
 * editing session, and never overwrites newer JSON or a policy refresh. */
export function LocalRuleEditor({
  objectId, objects, custom, configText, disabled, hmax, hmin, onChange, pending, onConsumed,
  sceneRevision, catalogRef, savedFields, reportGeneration,
}: {
  objectId: string;
  objects: NonNullable<SceneResource["objects"]>;
  custom: boolean;
  configText: string;
  disabled: boolean;
  hmax: number | null;
  hmin: number | null;
  onChange: (text: string, custom: boolean) => void;
  pending: LocalMeshEdit | null;
  onConsumed: () => void;
  sceneRevision: number | null;
  catalogRef: { current: CadCatalog | null | undefined };
  savedFields: unknown;
  reportGeneration?: string | null;
}) {
  const { bus } = useKernel();
  const parsed = useMemo(() => readConfig(configText), [configText]);
  const rules = useMemo(() => readLocalMeshRules(parsed?.fields), [parsed]);
  const [selected, setSelected] = useState<string | null>(null);
  const [feedback, setFeedback] = useState<string | null>(null);
  const [history, setHistory] = useState<History | null>(null);
  const synced = history?.current.text === configText && history.current.custom === custom ? history : null;
  const active = selected === null ? rules[0] : rules.find((r) => r.id === selected);
  const invalid = parsed ? validateLocalMeshFields(parsed.fields, objectId, objects) : "Correct the advanced policy JSON before editing rules.";
  const convertible = parsed?.fields.filter((field) => manualBoxGeometry(field) !== null).length ?? 0;
  const woodpile = ownerWoodpile(objects.find((obj) => obj.id === objectId));
  const sizeError = !invalid && custom ? minimumSizeConflict(rules, hmin, woodpile) : null;
  const editingCad = active?.target.kind === "cad";
  const summary = active?.enabled && !editingCad && !invalid && custom ? localRuleSummary(active, rules, woodpile) : null;
  const preview = active?.enabled && !editingCad && !invalid && custom && !disabled ? active : null;

  useEffect(() => {
    bus.emit("mesh:local-rule-preview", { objectId, rule: preview, editing: !disabled && !editingCad,
      rules: !disabled && !invalid && custom ? rules : [], background: hmax });
  }, [bus, custom, disabled, editingCad, hmax, invalid, objectId, preview, rules]);
  useEffect(() => () => {
    bus.emit("mesh:local-rule-preview", { objectId, rule: null, editing: false });
  }, [bus, objectId]);

  function restore(snapshot: Snapshot) {
    setFeedback(null);
    setSelected(snapshot.selected);
    onChange(snapshot.text, snapshot.custom);
  }

  function commit(fields: unknown[], activeId: string | null) {
    if (!parsed || disabled) return;
    const next = { ...parsed.config };
    if (fields.length) next.size_fields = fields;
    else delete next.size_fields;
    const current = { text: JSON.stringify(next, null, 2), custom: true, selected: activeId };
    const previous = { text: configText, custom, selected: active?.id ?? null };
    setHistory({ past: [...(synced ? synced.past.slice(-49) : []), previous], current, future: [] });
    restore(current);
  }

  function edit(request: LocalMeshEdit) {
    if (!parsed || disabled) return;
    try {
      if (request.ruleId && !request.patch && !request.target && !request.duplicate && !request.remove) {
        if (!rules.some((r) => r.id === request.ruleId)) {
          throw new Error("The requested rule no longer exists. Choose a rule again.");
        }
        setSelected(request.ruleId);
        setFeedback(null);
        return;
      }
      const target = request.target ?? request.patch?.target;
      if (woodpile && target && !target.state && (target.kind === "layers" || target.kind === "crossing")) {
        const { state, inner_state } = woodpileMetrics(woodpile);
        request = { ...request, target: { ...target, state, inner_state } };
      }
      const result = editLocalMeshRule(parsed.fields, request, hmax && hmax > 0 ? hmax / 2 : 2e-9);
      commit(result.fields, result.activeId);
    } catch (error) {
      setFeedback(error instanceof Error ? error.message : "The local rule could not be updated.");
    }
  }

  const consumed = useRef<LocalMeshEdit | null>(null);
  const handlePendingEdit = useEffectEvent((request: LocalMeshEdit) => {
    if (request.openCad) {
      const existing = rules.find(r => r.target.kind === "cad" && r.target.level === "edge");
      const size = Math.max(hmin ?? 0, hmax && hmax > 0 ? hmax / 2 : 2e-9);
      edit(existing ? { ruleId: existing.id } : {
        target: { ...defaultCadTarget(size), hmin: Math.max(hmin ?? 0, size / 2) },
        patch: { name: "CAD edges", hmax: size },
      });
    } else edit(request);
    onConsumed();
  });
  useEffect(() => {
    if (!pending || disabled || consumed.current === pending) return;
    consumed.current = pending;
    handlePendingEdit(pending);
  }, [pending, disabled]);

  function travel(direction: "past" | "future") {
    if (!synced) return;
    const previous = synced[direction].at(-1);
    if (!previous) return;
    setHistory({
      current: previous,
      past: direction === "past" ? synced.past.slice(0, -1) : [...synced.past, synced.current],
      future: direction === "future" ? synced.future.slice(0, -1) : [...synced.future, synced.current],
    });
    restore(previous);
  }

  return (
    <fieldset className="min-w-0 space-y-2" disabled={disabled} data-slot="local-mesh-rules">
      <legend className="font-medium">Local size rules</legend>
      <div className="flex flex-wrap items-center gap-1">
        <Button type="button" variant="primary" size="sm" disabled={!parsed} onClick={() => edit({})}>
          Add rule
        </Button>
        <Button type="button" size="icon" aria-label="Duplicate rule" disabled={!active}
          onClick={() => edit({ ruleId: active?.id, duplicate: true })}><Copy aria-hidden="true" size={14} /></Button>
        <Button type="button" size="icon" aria-label="Delete rule" disabled={!active}
          onClick={() => edit({ ruleId: active?.id, remove: true })}><Trash2 aria-hidden="true" size={14} /></Button>
        <Button type="button" size="icon" aria-label="Undo rule edit" disabled={!synced?.past.length}
          onClick={() => travel("past")}><Undo2 aria-hidden="true" size={14} /></Button>
        <Button type="button" size="icon" aria-label="Redo rule edit" disabled={!synced?.future.length}
          onClick={() => travel("future")}><Redo2 aria-hidden="true" size={14} /></Button>
      </div>
      {parsed && <MaterialPairPicker
        objects={objects}
        objectId={objectId}
        initialSize={hmax && hmax > 0 ? hmax / 2 : 2e-9}
        onAdd={(added) => {
          if (!disabled && added.length) {
            commit([...parsed.fields, ...added.map((params) => ({ kind: "LocalRule", params }))], added[0].id);
          }
        }}
      />}
      {convertible > 0 && parsed && (
        <Button size="sm" type="button" onClick={() => {
          const fields = migrateManualBoxes(parsed.fields);
          commit(fields, readLocalMeshRules(fields)[0]?.id ?? null);
        }}>Convert manual boxes ({convertible})</Button>
      )}
      {!custom && <p className="text-fm-muted">Editing a rule creates a custom object policy on Apply.</p>}
      {rules.length > 0 && (
        <ol className="max-h-44 space-y-1 overflow-y-auto" aria-label="Local size rules">
          {rules.map((r, i) => (
            <li key={r.id + ":" + i}>
              <Button type="button" size="sm" className="w-full justify-between"
                variant={active?.id === r.id ? "secondary" : "ghost"}
                aria-pressed={active?.id === r.id}
                onClick={() => edit({ ruleId: r.id })}>
                <span className="truncate">{i + 1}. {typeof r.name === "string" && r.name || "Untitled rule"}</span>
                <span className="shrink-0 tabular-nums">
                  {r.enabled && Number.isFinite(r.hmax) ? Number((r.hmax * 1e9).toPrecision(5)) + " nm" : "Off"}
                </span>
              </Button>
            </li>
          ))}
        </ol>
      )}
      <div role="status" className="break-words">{feedback ?? invalid ?? sizeError}</div>
      {summary && <div className="space-y-1 text-xs tabular-nums" data-slot="local-rule-preview">
        <p>Expected targets · {summary.selected} of {summary.expected} selected</p>
        {summary.overlaps.length > 0 && <p>
          Overlap · {summary.overlaps.map((r) => r.name).join(", ")}. The smaller size wins.
        </p>}
        {summary.volumeUnits == null
          ? <p>Cost needs resolved geometry.</p>
          : <p>Volume estimate V/h³ · {summary.volumeUnits.toLocaleString("en-US", { maximumSignificantDigits: 3 })} cubic cells</p>}
        <p className="text-fm-muted">
          Estimate excludes clipping, transitions and overlap. Actual tetrahedron counts vary.
          Overlap checks cover matching targets and boxes or spheres in the same frame.
        </p>
      </div>}
      {active && woodpile && (active.target.kind === "layers" || active.target.kind === "crossing") &&
        <div className="flex flex-wrap items-center gap-2">
          <span>Inner contact · {active.target.inner_state ?? "Solid rods"}</span>
          <Button size="sm" type="button" onClick={() => {
            const { state, inner_state } = woodpileMetrics(woodpile);
            edit({ ruleId: active.id, target: { ...active.target, state, inner_state } });
          }}>Rebind contact</Button>
        </div>}
      {active && <LocalRuleInputs key={active.id} rule={active} objectId={objectId} objects={objects}
        patch={(patch) => edit({ ruleId: active.id, patch })} />}
      {active && editingCad && (!active.target.level || !Object.hasOwn(cadLevels, active.target.level)
        ? <Button size="sm" type="button" onClick={() => edit({ ruleId: active.id, target: defaultCadTarget(active.hmax) })}>Reset invalid CAD selector</Button>
        : <CadRuleEditor
        rule={active} objectId={objectId} sceneRevision={sceneRevision} catalogRef={catalogRef}
        ownerName={objects.find(o => o.id === objectId)?.name ?? objectId}
        background={hmax} active={!disabled}
        saved={readLocalMeshRules(savedFields).find(r => r.id === active.id)}
        generation={reportGeneration}
        patch={(target) => edit({ ruleId: active.id, target })}
      />)}
    </fieldset>
  );
}
