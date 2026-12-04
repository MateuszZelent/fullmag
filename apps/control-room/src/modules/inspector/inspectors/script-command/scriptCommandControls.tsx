"use client";

import { ArrowUpRight, Database, Plus, Search, Sparkles, Trash2, X } from "lucide-react";
import { useMemo, useState } from "react";

import {
  buildInsertKwargEdit,
  buildRemoveKwargEdit,
  scriptEditorStore,
  type ByteRange,
  type DslSchema,
  type ParamSpec,
  type ParsedCallArg,
  type ParsedCommand,
  type ScriptAnalysis,
  type ScriptMaterialCatalogItem,
} from "@/modules/script-editor/public";
import type { ScriptCursorSelectionRef } from "@/kernel/selection/selectionTypes";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";
import { Input } from "@/shared/ui/Input";
import { Switch } from "@/shared/ui/Switch";

import type { UnitOption } from "../../shared";
import {
  buildMaterialLibraryScriptPatch,
  defaultSnippetForParam,
  type EnumChoiceOption,
} from "./scriptCommandHelpers";

export function QuantityOrAutoControl({
  paramName,
  value,
  units,
  unitSuffix,
  onChange,
}: {
  readonly paramName: string;
  readonly value: unknown;
  readonly units?: readonly [UnitOption, ...UnitOption[]];
  readonly unitSuffix?: string | null;
  readonly onChange: (next: number | "auto") => void;
}) {
  const isAuto = value === "auto" || (typeof value === "string" && value.trim() === "auto");
  const numericSi = typeof value === "number" && Number.isFinite(value) ? value : 1e-12;
  const [unitIndex, setUnitIndex] = useState(0);
  const activeUnit = units?.[unitIndex] ?? {
    unit: unitSuffix ?? "",
    toSiFactor: 1,
  };
  const displayVal = numericSi / activeUnit.toSiFactor;
  const [rawText, setRawText] = useState(() => String(Number(displayVal.toPrecision(6))));

  return (
    <div
      className="flex flex-col gap-1.5"
      data-control="quantity-or-auto"
      data-param-name={paramName}
    >
      <div className="flex items-center justify-between gap-2">
        <span className="text-xs text-[var(--fm-text-muted)]">
          {isAuto ? "Automatic (solver-chosen)" : "Explicit value"}
        </span>
        <label className="flex items-center gap-1.5 text-xs text-[var(--fm-text)]">
          <span>Auto</span>
          <Switch
            aria-label={`${paramName} automatic mode`}
            checked={isAuto}
            onCheckedChange={(checked) => {
              if (checked) {
                onChange("auto");
              } else {
                const parsed = Number(rawText);
                const si =
                  Number.isFinite(parsed) && parsed > 0
                    ? parsed * activeUnit.toSiFactor
                    : numericSi;
                onChange(si);
              }
            }}
          />
        </label>
      </div>
      {!isAuto ? (
        <div className="flex items-center gap-1.5">
          <Input
            aria-label={`${paramName} value`}
            className="h-fm-control-sm flex-1 font-mono"
            type="text"
            value={rawText}
            onBlur={() => {
              const parsed = Number(rawText.replace(/_/g, ""));
              if (Number.isFinite(parsed)) {
                onChange(parsed * activeUnit.toSiFactor);
              }
            }}
            onChange={(event) => {
              const next = event.target.value;
              setRawText(next);
              const parsed = Number(next.replace(/_/g, ""));
              if (Number.isFinite(parsed)) {
                onChange(parsed * activeUnit.toSiFactor);
              }
            }}
          />
          {units && units.length > 1 ? (
            <select
              aria-label={`${paramName} unit`}
              className="h-fm-control-sm rounded border border-[var(--fm-border)] bg-[var(--fm-surface-2)] px-1.5 text-xs text-[var(--fm-text)]"
              value={unitIndex}
              onChange={(event) => {
                const nextIdx = Number(event.target.value);
                setUnitIndex(nextIdx);
                const nextUnit = units[nextIdx] ?? units[0];
                setRawText(String(Number((numericSi / nextUnit.toSiFactor).toPrecision(6))));
              }}
            >
              {units.map((opt, idx) => (
                <option key={opt.unit} value={idx}>
                  {opt.unit}
                </option>
              ))}
            </select>
          ) : activeUnit.unit ? (
            <span className="text-xs text-[var(--fm-text-muted)]">
              {activeUnit.unit}
            </span>
          ) : null}
        </div>
      ) : null}
    </div>
  );
}

export function Vec2Control({
  paramName,
  value,
  units,
  unitSuffix,
  onChange,
}: {
  readonly paramName: string;
  readonly value: readonly [number, number];
  readonly units?: readonly [UnitOption, ...UnitOption[]];
  readonly unitSuffix?: string | null;
  readonly onChange: (next: readonly [number, number]) => void;
}) {
  const [unitIndex, setUnitIndex] = useState(0);
  const activeUnit = units?.[unitIndex] ?? {
    unit: unitSuffix ?? "",
    toSiFactor: 1,
  };

  const commitAxis = (axis: 0 | 1, raw: string) => {
    const parsed = Number(raw.replace(/_/g, ""));
    if (!Number.isFinite(parsed)) return;
    const nextSi = parsed * activeUnit.toSiFactor;
    const next: [number, number] = [value[0], value[1]];
    next[axis] = nextSi;
    onChange(next);
  };

  return (
    <div
      className="flex items-center gap-1.5"
      data-control="vec2"
      data-param-name={paramName}
    >
      {(["x", "y"] as const).map((axisLabel, idx) => (
        <label
          key={axisLabel}
          className="flex flex-1 items-center gap-1 text-xs text-[var(--fm-text-muted)]"
        >
          <span className="font-mono uppercase">{axisLabel}</span>
          <Input
            aria-label={`${paramName} ${axisLabel}`}
            className="h-fm-control-sm font-mono"
            defaultValue={String(
              Number((value[idx as 0 | 1] / activeUnit.toSiFactor).toPrecision(6)),
            )}
            key={`${paramName}-${axisLabel}-${value[idx as 0 | 1]}-${unitIndex}`}
            type="text"
            onBlur={(event) => commitAxis(idx as 0 | 1, event.target.value)}
            onKeyDown={(event) => {
              if (event.key === "Enter") {
                commitAxis(idx as 0 | 1, event.currentTarget.value);
              }
            }}
          />
        </label>
      ))}
      {units && units.length > 1 ? (
        <select
          aria-label={`${paramName} unit`}
          className="h-fm-control-sm rounded border border-[var(--fm-border)] bg-[var(--fm-surface-2)] px-1.5 text-xs text-[var(--fm-text)]"
          value={unitIndex}
          onChange={(event) => setUnitIndex(Number(event.target.value))}
        >
          {units.map((opt, idx) => (
            <option key={opt.unit} value={idx}>
              {opt.unit}
            </option>
          ))}
        </select>
      ) : activeUnit.unit ? (
        <span className="text-xs text-[var(--fm-text-muted)]">
          {activeUnit.unit}
        </span>
      ) : null}
    </div>
  );
}

export function StringListControl({
  paramName,
  items,
  options,
  onChange,
}: {
  readonly paramName: string;
  readonly items: readonly string[];
  readonly options: readonly EnumChoiceOption[];
  readonly onChange: (next: readonly string[]) => void;
}) {
  const [filter, setFilter] = useState("");
  const [customDraft, setCustomDraft] = useState("");
  const selectedSet = useMemo(() => new Set(items), [items]);

  const toggleItem = (value: string) => {
    if (selectedSet.has(value)) {
      onChange(items.filter((v) => v !== value));
    } else {
      onChange([...items, value]);
    }
  };

  const filteredOptions = useMemo(() => {
    const q = filter.trim().toLowerCase();
    if (!q) return options;
    return options.filter(
      (opt) =>
        opt.value.toLowerCase().includes(q) ||
        opt.label.toLowerCase().includes(q),
    );
  }, [filter, options]);

  return (
    <div
      className="flex flex-col gap-2"
      data-control="string-list"
      data-param-name={paramName}
    >
      <div className="flex flex-wrap gap-1">
        {items.length === 0 ? (
          <span className="text-xs text-[var(--fm-text-muted)]">
            No items selected.
          </span>
        ) : (
          items.map((item) => (
            <Badge
              key={item}
              className="flex items-center gap-1 font-mono"
              variant="secondary"
            >
              <span>{item}</span>
              <button
                aria-label={`Remove ${item} from ${paramName}`}
                className="rounded hover:text-[var(--fm-text)]"
                type="button"
                onClick={() => toggleItem(item)}
              >
                <X aria-hidden="true" size={11} />
              </button>
            </Badge>
          ))
        )}
      </div>

      {options.length > 0 ? (
        <div className="flex flex-col gap-1.5 rounded border border-[var(--fm-border-subtle)] bg-[var(--fm-surface-2)] p-2">
          {options.length > 8 ? (
            <div className="relative">
              <Search
                aria-hidden="true"
                className="pointer-events-none absolute left-2 top-1/2 -translate-y-1/2 text-[var(--fm-text-muted)]"
                size={12}
              />
              <Input
                aria-label={`Filter ${paramName} choices`}
                className="h-fm-control-sm pl-6 text-xs"
                placeholder={`Filter ${options.length} choices...`}
                value={filter}
                onChange={(event) => setFilter(event.target.value)}
              />
            </div>
          ) : null}
          <div className="flex max-h-36 flex-wrap gap-1 overflow-y-auto">
            {filteredOptions.map((opt) => {
              const active = selectedSet.has(opt.value);
              return (
                <Button
                  key={opt.value}
                  aria-pressed={active}
                  size="sm"
                  title={opt.label !== opt.value ? opt.label : undefined}
                  type="button"
                  variant={active ? "primary" : "ghost"}
                  onClick={() => toggleItem(opt.value)}
                >
                  <span className="font-mono text-[11px]">{opt.value}</span>
                </Button>
              );
            })}
          </div>
        </div>
      ) : (
        <div className="flex items-center gap-1.5">
          <Input
            aria-label={`Add item to ${paramName}`}
            className="h-fm-control-sm flex-1 font-mono"
            placeholder="Add value..."
            value={customDraft}
            onChange={(event) => setCustomDraft(event.target.value)}
            onKeyDown={(event) => {
              if (event.key === "Enter" && customDraft.trim()) {
                event.preventDefault();
                if (!selectedSet.has(customDraft.trim())) {
                  onChange([...items, customDraft.trim()]);
                }
                setCustomDraft("");
              }
            }}
          />
          <Button
            size="sm"
            type="button"
            variant="secondary"
            onClick={() => {
              const trimmed = customDraft.trim();
              if (!trimmed) return;
              if (!selectedSet.has(trimmed)) {
                onChange([...items, trimmed]);
              }
              setCustomDraft("");
            }}
          >
            <Plus aria-hidden="true" size={12} />
            <span>Add</span>
          </Button>
        </div>
      )}
    </div>
  );
}

export function NestedCommandJumpControl({
  nestedCommand,
  rawText,
  onJump,
}: {
  readonly nestedCommand: ParsedCommand;
  readonly rawText: string;
  readonly onJump: (span: ByteRange, line: number) => void;
}) {
  return (
    <div
      className="flex flex-col gap-1.5 rounded border border-[var(--fm-border-subtle)] bg-[var(--fm-surface-2)] px-2.5 py-2"
      data-nested-callee={nestedCommand.callee}
    >
      <div className="flex items-center justify-between gap-2">
        <code className="truncate text-xs text-[var(--fm-text)]">{rawText}</code>
        <Button
          size="sm"
          type="button"
          variant="secondary"
          onClick={() => onJump(nestedCommand.span, nestedCommand.start.line)}
        >
          <span>{`Inspect ${nestedCommand.callee}`}</span>
          <ArrowUpRight aria-hidden="true" size={12} />
        </Button>
      </div>
    </div>
  );
}

export function OptionalParamsControls({
  optionalParams,
  removableArgs,
  activeSpan,
  schema,
  testId = "optional-params-controls",
}: {
  readonly optionalParams: readonly ParamSpec[];
  readonly removableArgs: readonly ParsedCallArg[];
  readonly activeSpan: ByteRange;
  readonly schema: DslSchema | null;
  readonly testId?: string;
}) {
  const [filter, setFilter] = useState("");

  const filteredParams = useMemo(() => {
    const q = filter.trim().toLowerCase();
    if (!q) return optionalParams;
    return optionalParams.filter(
      (p) =>
        p.name.toLowerCase().includes(q) ||
        (p.meaning ?? "").toLowerCase().includes(q) ||
        (p.unit ?? "").toLowerCase().includes(q),
    );
  }, [filter, optionalParams]);

  return (
    <div className="flex flex-col gap-2" data-testid={testId}>
      {optionalParams.length > 8 ? (
        <div className="relative">
          <Search
            aria-hidden="true"
            className="pointer-events-none absolute left-2 top-1/2 -translate-y-1/2 text-[var(--fm-text-muted)]"
            size={12}
          />
          <Input
            aria-label="Filter optional parameters"
            className="h-fm-control-sm pl-6 text-xs"
            placeholder={`Search all ${optionalParams.length} optional parameters...`}
            value={filter}
            onChange={(event) => setFilter(event.target.value)}
          />
        </div>
      ) : null}

      <div className="fm-script-inspector__actions flex max-h-56 flex-wrap gap-1.5 overflow-y-auto">
        {filteredParams.map((param) => {
          const titleParts = [
            param.meaning || null,
            param.unit ? `[${param.unit}]` : null,
            param.default_repr ? `default=${param.default_repr}` : null,
          ].filter(Boolean);
          return (
            <Button
              key={`add-${param.name}`}
              size="sm"
              title={titleParts.join(" · ") || undefined}
              type="button"
              variant={param.required ? "primary" : "secondary"}
              onClick={() => {
                const snap = scriptEditorStore.getSnapshot();
                if (
                  snap.analyzedBufferRevision === null ||
                  snap.analyzedBufferRevision !== snap.bufferRevision
                ) {
                  return;
                }
                const edit = buildInsertKwargEdit(
                  snap.bufferSource,
                  activeSpan,
                  param.name,
                  defaultSnippetForParam(param, schema),
                );
                if (edit) {
                  scriptEditorStore.applyInspectorTextPatch({
                    edits: [edit],
                    expectedBufferRevision: snap.analyzedBufferRevision,
                    requireFreshAnalysis: true,
                  });
                }
              }}
            >
              <Plus aria-hidden="true" size={12} />
              <span>{`${param.name}${param.required ? " *" : ""}`}</span>
              {param.unit ? (
                <span className="text-[10px] opacity-75">{param.unit}</span>
              ) : null}
            </Button>
          );
        })}

        {removableArgs.map((arg) => (
          <Button
            key={`remove-${arg.name}`}
            size="sm"
            type="button"
            variant="ghost"
            onClick={() => {
              const snap = scriptEditorStore.getSnapshot();
              if (
                snap.analyzedBufferRevision === null ||
                snap.analyzedBufferRevision !== snap.bufferRevision
              ) {
                return;
              }
              const edit = buildRemoveKwargEdit(snap.bufferSource, arg.span);
              if (edit) {
                scriptEditorStore.applyInspectorTextPatch({
                  edits: [edit],
                  expectedBufferRevision: snap.analyzedBufferRevision,
                  requireFreshAnalysis: true,
                });
              }
            }}
          >
            <Trash2 aria-hidden="true" size={12} />
            <span>{`Remove ${arg.name}`}</span>
          </Button>
        ))}
      </div>
    </div>
  );
}

function formatMaterialSummaryPills(item: ScriptMaterialCatalogItem): string[] {
  const props = item.properties ?? {};
  const pills: string[] = [];
  if (typeof props.Ms === "number" && Number.isFinite(props.Ms) && props.Ms > 0) {
    pills.push(`Ms ${(props.Ms / 1e3).toFixed(0)} kA/m`);
  }
  if (typeof props.Aex === "number" && Number.isFinite(props.Aex) && props.Aex > 0) {
    pills.push(`Aex ${(props.Aex * 1e12).toFixed(1)} pJ/m`);
  }
  if (typeof props.alpha === "number" && Number.isFinite(props.alpha)) {
    pills.push(`α ${props.alpha}`);
  }
  if (typeof props.Dind === "number" && Number.isFinite(props.Dind) && Math.abs(props.Dind) > 0) {
    pills.push(`Dind ${(props.Dind * 1e3).toFixed(1)} mJ/m²`);
  }
  if (typeof props.Dbulk === "number" && Number.isFinite(props.Dbulk) && Math.abs(props.Dbulk) > 0) {
    pills.push(`Dbulk ${(props.Dbulk * 1e3).toFixed(1)} mJ/m²`);
  }
  return pills;
}

export function ScriptMaterialLibrarySection({
  entries,
  analysis,
  activeCommand,
  cursorRef,
}: {
  readonly entries: readonly ScriptMaterialCatalogItem[];
  readonly analysis: ScriptAnalysis | null;
  readonly activeCommand: ParsedCommand | null;
  readonly cursorRef: ScriptCursorSelectionRef | null;
}) {
  const [query, setQuery] = useState("");
  const [feedback, setFeedback] = useState<string | null>(null);

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    if (!q) return entries;
    return entries.filter(
      (entry) =>
        entry.name.toLowerCase().includes(q) ||
        entry.id.toLowerCase().includes(q) ||
        (entry.family ?? "").toLowerCase().includes(q) ||
        (entry.summary ?? "").toLowerCase().includes(q),
    );
  }, [entries, query]);

  const applyItem = (
    item: ScriptMaterialCatalogItem,
    mode: "values" | "library_ref",
  ) => {
    const snap = scriptEditorStore.getSnapshot();
    if (
      snap.analyzedBufferRevision === null ||
      snap.analyzedBufferRevision !== snap.bufferRevision
    ) {
      return;
    }
    const result = buildMaterialLibraryScriptPatch({
      source: snap.bufferSource,
      analysis: snap.analysis ?? analysis,
      activeCommand,
      cursorRef,
      item,
      mode,
    });
    if (result.edits.length > 0) {
      scriptEditorStore.applyInspectorTextPatch({
        edits: result.edits,
        expectedBufferRevision: snap.analyzedBufferRevision,
        requireFreshAnalysis: true,
        coalesceKey: `script.material-library:${item.id}:${mode}`,
      });
    }
    if (result.skippedProtected.length > 0) {
      setFeedback(
        `Applied ${result.appliedFields.join(", ") || "none"}; preserved Option-A protected: ${result.skippedProtected.join(", ")}.`,
      );
    } else if (result.appliedFields.length > 0) {
      setFeedback(
        mode === "library_ref"
          ? `Linked ${item.name} (${item.pythonRef}).`
          : `Applied ${item.name} (${result.appliedFields.join(", ")}).`,
      );
    } else {
      setFeedback(`No patchable material fields found for ${item.name}.`);
    }
  };

  if (entries.length === 0) {
    return (
      <div
        className="flex items-center gap-2 rounded border border-[var(--fm-border-subtle)] bg-[var(--fm-surface-2)] px-2.5 py-2 text-xs text-[var(--fm-text-muted)]"
        data-testid="script-material-library-empty"
      >
        <Database aria-hidden="true" size={13} />
        <span>Material Library catalog is loading or empty.</span>
      </div>
    );
  }

  return (
    <div
      className="flex flex-col gap-2"
      data-testid="script-material-library-picker"
    >
      <div className="relative">
        <Search
          aria-hidden="true"
          className="pointer-events-none absolute left-2 top-1/2 -translate-y-1/2 text-[var(--fm-text-muted)]"
          size={12}
        />
        <Input
          aria-label="Search Material Library"
          className="h-fm-control-sm pl-6 text-xs"
          placeholder={`Search ${entries.length} library materials...`}
          value={query}
          onChange={(event) => setQuery(event.target.value)}
        />
      </div>

      {feedback ? (
        <div
          className="rounded border border-[var(--fm-border-subtle)] bg-[var(--fm-surface-2)] px-2 py-1 text-[11px] text-[var(--fm-text-muted)]"
          data-testid="script-material-library-feedback"
        >
          {feedback}
        </div>
      ) : null}

      <div className="flex max-h-60 flex-col gap-1.5 overflow-y-auto">
        {filtered.map((item) => {
          const pills = formatMaterialSummaryPills(item);
          return (
            <div
              key={item.id}
              className="flex flex-col gap-1.5 rounded border border-[var(--fm-border-subtle)] bg-[var(--fm-surface-2)] p-2"
              data-material-id={item.id}
            >
              <div className="flex items-center justify-between gap-2">
                <span className="truncate text-xs font-medium text-[var(--fm-text)]">
                  {item.name}
                </span>
                <Badge variant={item.kind === "published" ? "accent" : "secondary"}>
                  {item.kind === "builtin"
                    ? "Built-in"
                    : item.kind === "published"
                      ? `${item.family}.${item.version}`
                      : item.kind}
                </Badge>
              </div>
              {pills.length > 0 ? (
                <div className="flex flex-wrap gap-1 text-[10px] font-mono text-[var(--fm-text-muted)]">
                  {pills.map((pill) => (
                    <span
                      key={pill}
                      className="rounded bg-[var(--fm-surface-1)] px-1.5 py-0.5"
                    >
                      {pill}
                    </span>
                  ))}
                </div>
              ) : null}
              <div className="flex flex-wrap gap-1.5">
                <Button
                  size="sm"
                  type="button"
                  variant="secondary"
                  onClick={() => applyItem(item, "values")}
                >
                  <Sparkles aria-hidden="true" size={11} />
                  <span>Apply values</span>
                </Button>
                {item.pythonRef ? (
                  <Button
                    size="sm"
                    type="button"
                    variant="ghost"
                    onClick={() => applyItem(item, "library_ref")}
                  >
                    <Database aria-hidden="true" size={11} />
                    <span>{`Use ${item.pythonRef}`}</span>
                  </Button>
                ) : null}
              </div>
            </div>
          );
        })}
      </div>
    </div>
  );
}
