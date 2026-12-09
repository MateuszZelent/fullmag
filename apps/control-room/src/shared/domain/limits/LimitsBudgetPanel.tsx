"use client";

import { RotateCcw, Save } from "lucide-react";
import { useEffect, useId, useRef, useState, type FormEvent } from "react";

import type { components } from "@/kernel/api/generated/openapi-v2-types";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";
import { Input } from "@/shared/ui/Input";

export type WorkspaceLimitsResource =
  components["schemas"]["WorkspaceLimitsResource"];
export type WorkspaceLimit = WorkspaceLimitsResource["limits"][number];
export type WorkspaceLimitMode = WorkspaceLimit["enforcement_mode"];

export type WorkspaceLimitChange =
  | {
      kind: "set";
      id: WorkspaceLimit["id"];
      value: number | null;
      enforcement_mode: WorkspaceLimitMode;
    }
  | { kind: "reset"; id: WorkspaceLimit["id"] }
  | { kind: "reset_all" };

export interface LimitsCapacity {
  storageFreeBytes: number | null;
  ramFreeBytes: number | null;
  gpus: readonly { name: string; freeBytes: number | null }[];
}

export interface LimitsBudgetPanelProps {
  policy: WorkspaceLimitsResource;
  capacity: LimitsCapacity;
  onChange: (change: WorkspaceLimitChange) => Promise<void>;
}

interface LimitDraft {
  inputValue: string;
  unlimited: boolean;
  enforcementMode: WorkspaceLimitMode;
  accepted: boolean;
}

interface UnitPresentation {
  factor: number;
  suffix: string;
  precision: number;
}

const CATEGORY_ORDER = [
  "storage_artifacts",
  "gpu_memory",
  "solvers_modal",
  "import_workspace",
  "timeouts",
] as const;

const CATEGORY_LABELS: Record<(typeof CATEGORY_ORDER)[number], string> = {
  storage_artifacts: "Storage & artifacts",
  gpu_memory: "GPU & memory",
  solvers_modal: "Solvers & modal analysis",
  import_workspace: "Import & workspace",
  timeouts: "Timeouts",
};

const MODE_LABELS: Record<string, string> = {
  allow_with_warning: "Allow with warning",
  warn_and_ask: "Ask before continuing",
  hard_block: "Block operation",
};

const GLOBAL_PENDING_KEY = "__reset_all__";
const GIB = 1024 ** 3;
const MIB = 1024 ** 2;

function unitPresentation(limit: WorkspaceLimit): UnitPresentation {
  const unit = String(limit.unit);
  if (unit === "bytes") {
    const usesGiB = limit.id === "modal_host_ram_bytes" || limit.id === "physical_ram_capacity";
    return !usesGiB && (limit.category === "gpu_memory" || limit.category === "import_workspace")
      ? { factor: MIB, suffix: "MiB", precision: 1 }
      : { factor: GIB, suffix: "GiB", precision: 3 };
  }
  if (unit === "seconds") return { factor: 1, suffix: "s", precision: 2 };
  if (unit === "percent") return { factor: 1, suffix: "%", precision: 1 };
  return { factor: 1, suffix: unit, precision: 0 };
}

function inputValueFor(limit: WorkspaceLimit, value: number | null): string {
  return value === null ? "" : String(value / unitPresentation(limit).factor);
}

function displayNumber(value: number, precision: number): string {
  return new Intl.NumberFormat(undefined, {
    maximumFractionDigits: precision,
    minimumFractionDigits: 0,
  }).format(value);
}

function displayLimitValue(limit: WorkspaceLimit, value: number | null): string {
  if (value === null) {
    if (isHardLimit(limit)) {
      return "Measured at runtime";
    }
    return limit.allows_unlimited ? "No soft limit" : "Not set";
  }
  const { factor, suffix, precision } = unitPresentation(limit);
  if (limit.unit === "bytes" && value > 0 && value / factor < 10 ** -precision) {
    return `${displayNumber(value, 0)} B`;
  }
  return `${displayNumber(value / factor, precision)} ${suffix}`;
}

function displayCapacityBytes(value: number | null): string {
  if (value === null) return "Capacity unavailable";
  if (value < 1024) return `${displayNumber(value, 0)} B free`;
  if (value < MIB) return `${displayNumber(value / 1024, 1)} KiB free`;
  if (value < GIB) return `${displayNumber(value / MIB, 1)} MiB free`;
  return `${displayNumber(value / GIB, 2)} GiB free`;
}

function isHardLimit(limit: WorkspaceLimit): boolean {
  return !limit.editable;
}

function isDefault(limit: WorkspaceLimit): boolean {
  return (
    limit.current_value === limit.default_value &&
    limit.enforcement_mode === limit.default_enforcement_mode
  );
}

function draftFromLimit(limit: WorkspaceLimit): LimitDraft {
  return {
    inputValue: inputValueFor(limit, limit.current_value),
    unlimited: limit.allows_unlimited && limit.current_value === null,
    enforcementMode: limit.enforcement_mode,
    accepted: false,
  };
}

function draftMatchesLimit(draft: LimitDraft, limit: WorkspaceLimit): boolean {
  if (!draft.unlimited && draft.inputValue.trim() === "") return false;
  const value = draft.unlimited
    ? null
    : Math.round(Number(draft.inputValue) * unitPresentation(limit).factor);
  return value === limit.current_value && draft.enforcementMode === limit.enforcement_mode;
}

function draftMatchesDefault(draft: LimitDraft, limit: WorkspaceLimit): boolean {
  if (!draft.unlimited && draft.inputValue.trim() === "") return false;
  const value = draft.unlimited
    ? null
    : Math.round(Number(draft.inputValue) * unitPresentation(limit).factor);
  return value === limit.default_value && draft.enforcementMode === limit.default_enforcement_mode;
}

function errorText(error: unknown): string {
  if (error instanceof Error && error.message.trim()) return error.message;
  return "Could not save this limit. Your draft is still here; try again.";
}

function validationMessage(
  input: HTMLInputElement,
  limit: WorkspaceLimit,
): string | null {
  if (input.validity.badInput) return "Enter a valid number.";
  if (input.validity.valueMissing) {
    return "Enter a value or choose No soft threshold.";
  }
  const unit = unitPresentation(limit);
  if (input.validity.rangeUnderflow && limit.min_value !== null) {
    return `Enter at least ${displayLimitValue(limit, limit.min_value)}.`;
  }
  if (input.validity.rangeOverflow && limit.max_value !== null) {
    return `Enter no more than ${displayLimitValue(limit, limit.max_value)}.`;
  }
  if (input.validity.stepMismatch) {
    return unit.suffix === "count"
      ? "Enter a whole number."
      : `Enter a valid ${unit.suffix} value.`;
  }
  return null;
}

function CapacityMetric({ label, value }: { label: string; value: string }) {
  return (
    <div className="min-w-0 rounded-[var(--fm-radius-field)] border border-[var(--fm-border-subtle)] bg-[var(--fm-section-bg)] px-3 py-2.5">
      <div className="truncate text-xs text-[var(--fm-text-muted)]">{label}</div>
      <div className="mt-1 truncate text-sm font-medium tabular-nums text-[var(--fm-text-primary)]">
        {value}
      </div>
    </div>
  );
}

export function LimitsBudgetPanel({
  policy,
  capacity,
  onChange,
}: LimitsBudgetPanelProps) {
  const idPrefix = useId();
  const [drafts, setDrafts] = useState<Record<string, LimitDraft>>({});
  const [fieldErrors, setFieldErrors] = useState<Record<string, string | undefined>>({});
  const [serverErrors, setServerErrors] = useState<Record<string, string | undefined>>({});
  const [globalError, setGlobalError] = useState<string | null>(null);
  const [pendingKeys, setPendingKeys] = useState<Set<string>>(() => new Set());
  const inFlight = useRef(new Set<string>());

  useEffect(() => {
    setDrafts((previous) => {
      let changed = false;
      const next = { ...previous };
      for (const limit of policy.limits) {
        const draft = next[limit.id];
        if (draft?.accepted && draftMatchesLimit(draft, limit)) {
          delete next[limit.id];
          changed = true;
        }
      }
      return changed ? next : previous;
    });
  }, [policy.limits]);

  const withDraft = (limit: WorkspaceLimit): LimitDraft =>
    drafts[limit.id] ?? draftFromLimit(limit);

  const setDraft = (limit: WorkspaceLimit, update: Partial<LimitDraft>) => {
    setDrafts((previous) => ({
      ...previous,
      [limit.id]: {
        ...(previous[limit.id] ?? draftFromLimit(limit)),
        ...update,
        accepted: false,
      },
    }));
    setServerErrors((previous) => ({ ...previous, [limit.id]: undefined }));
  };

  const setPending = (key: string, pending: boolean) => {
    setPendingKeys((previous) => {
      const next = new Set(previous);
      if (pending) next.add(key);
      else next.delete(key);
      return next;
    });
  };

  const runChange = async (
    key: string,
    change: WorkspaceLimitChange,
    acceptDraft?: { id: string; draft: LimitDraft },
  ) => {
    if (inFlight.current.size > 0) return;
    inFlight.current.add(key);
    setPending(key, true);
    if (key === GLOBAL_PENDING_KEY) setGlobalError(null);
    else setServerErrors((previous) => ({ ...previous, [key]: undefined }));

    try {
      await onChange(change);
      if (acceptDraft) {
        setDrafts((previous) => ({ ...previous, [acceptDraft.id]: acceptDraft.draft }));
      } else if (change.kind === "reset_all") {
        setServerErrors({});
        setFieldErrors({});
        setDrafts((previous) => {
          const next = { ...previous };
          for (const limit of policy.limits) {
            if (isHardLimit(limit)) continue;
            next[limit.id] = {
              inputValue: inputValueFor(limit, limit.default_value),
              unlimited: limit.allows_unlimited && limit.default_value === null,
              enforcementMode: limit.default_enforcement_mode,
              accepted: true,
            };
          }
          return next;
        });
      }
    } catch (error) {
      const message = errorText(error);
      if (key === GLOBAL_PENDING_KEY) setGlobalError(message);
      else setServerErrors((previous) => ({ ...previous, [key]: message }));
    } finally {
      inFlight.current.delete(key);
      setPending(key, false);
    }
  };

  const groupedLimits: { category: string; label: string; limits: WorkspaceLimit[] }[] = CATEGORY_ORDER.map((category) => ({
    category,
    label: CATEGORY_LABELS[category],
    limits: policy.limits.filter((limit) => limit.category === category),
  })).filter((group) => group.limits.length > 0);
  const otherLimits = policy.limits.filter(
    (limit) => !CATEGORY_ORDER.includes(limit.category as (typeof CATEGORY_ORDER)[number]),
  );
  if (otherLimits.length > 0) {
    groupedLimits.push({ category: "other_limits", label: "Other limits", limits: otherLimits });
  }

  const hasEditableOverrides = policy.limits.some(
    (limit) => !isHardLimit(limit) && !isDefault(limit),
  );
  const resetAllPending = pendingKeys.has(GLOBAL_PENDING_KEY);

  const resetAll = () => {
    void runChange(GLOBAL_PENDING_KEY, { kind: "reset_all" });
  };

  return (
    <section className="flex min-w-0 flex-col gap-5 text-[var(--fm-text-primary)]">
      <header className="flex flex-wrap items-start justify-between gap-3">
        <div className="min-w-0">
          <h2 className="m-0 text-lg font-semibold tracking-tight">Limits &amp; budgets</h2>
          <p className="mb-0 mt-1 max-w-3xl text-sm text-[var(--fm-text-secondary)]">
            Set workspace thresholds for storage, memory, imports and operation time. The measured capacity below is refreshed separately.
          </p>
        </div>
        <Button
          disabled={!hasEditableOverrides || resetAllPending || pendingKeys.size > 0}
          disabledReason={!hasEditableOverrides ? "All editable limits are already at their defaults." : undefined}
          onClick={resetAll}
          size="sm"
          type="button"
          variant="secondary"
        >
          <RotateCcw aria-hidden="true" size={14} />
          Reset all
        </Button>
      </header>

      <section
        aria-label="Current capacity"
        className="rounded-[var(--fm-radius-section)] border border-[var(--fm-border-subtle)] bg-[var(--fm-glass)] p-3 sm:p-4"
      >
        <div className="mb-3 flex flex-wrap items-baseline justify-between gap-2">
          <h3 className="m-0 text-sm font-semibold">Current capacity</h3>
        </div>
        <div className="grid grid-cols-1 gap-2 sm:grid-cols-2 xl:grid-cols-3">
          <CapacityMetric label="Free disk space" value={displayCapacityBytes(capacity.storageFreeBytes)} />
          <CapacityMetric label="Free RAM on the host" value={displayCapacityBytes(capacity.ramFreeBytes)} />
          {capacity.gpus.length === 0 ? (
            <CapacityMetric label="GPU memory" value="Capacity unavailable" />
          ) : (
            capacity.gpus.map((gpu, index) => (
              <CapacityMetric
                key={`${gpu.name}-${index}`}
                label={`${gpu.name} free VRAM`}
                value={displayCapacityBytes(gpu.freeBytes)}
              />
            ))
          )}
        </div>
      </section>

      {globalError ? (
        <p className="m-0 rounded-md border border-[var(--fm-danger)] px-3 py-2 text-sm text-[var(--fm-danger-text)]" role="alert">
          {globalError}
        </p>
      ) : null}

      {groupedLimits.map((group) => (
        <section
          aria-labelledby={`${idPrefix}-${group.category}-heading`}
          className="min-w-0"
          key={group.category}
        >
          <header className="mb-2 flex items-center justify-between gap-3">
            <h3 className="m-0 text-sm font-semibold text-[var(--fm-text-primary)]" id={`${idPrefix}-${group.category}-heading`}>
              {group.label}
            </h3>
          </header>
          <div className="divide-y divide-[var(--fm-border-subtle)] overflow-hidden rounded-[var(--fm-radius-section)] border border-[var(--fm-border-subtle)] bg-[var(--fm-glass)]">
            {group.limits.map((limit) => {
              const draft = withDraft(limit);
              const hard = isHardLimit(limit);
              const changed = !hard && !draft.accepted && !draftMatchesLimit(draft, limit);
              const rowPending = pendingKeys.has(limit.id);
              const busy = pendingKeys.size > 0;
              const fieldId = `${idPrefix}-${limit.id}-value`;
              const descriptionId = `${fieldId}-description`;
              const hintId = `${fieldId}-hint`;
              const errorId = `${fieldId}-error`;
              const fieldError = fieldErrors[limit.id];
              const serverError = serverErrors[limit.id];
              const { factor, suffix } = unitPresentation(limit);
              const modeOptions = [...new Set([
                ...limit.allowed_enforcement_modes,
                draft.enforcementMode,
              ])];
              const currentDisplay = displayLimitValue(limit, limit.current_value);
              const defaultDisplay = displayLimitValue(limit, limit.default_value);

              const handleSubmit = (event: FormEvent<HTMLFormElement>) => {
                event.preventDefault();
                if (busy || !changed) return;
                const nextValue = draft.unlimited
                  ? null
                  : Math.round(Number(draft.inputValue) * factor);
                void runChange(
                  limit.id,
                  {
                    kind: "set",
                    id: limit.id,
                    value: nextValue,
                    enforcement_mode: draft.enforcementMode,
                  },
                  { id: limit.id, draft: { ...draft, accepted: true } },
                );
              };

              const handleReset = () => {
                void runChange(
                  limit.id,
                  { kind: "reset", id: limit.id },
                  {
                    id: limit.id,
                    draft: {
                      inputValue: inputValueFor(limit, limit.default_value),
                      unlimited: limit.default_value === null,
                      enforcementMode: limit.default_enforcement_mode,
                      accepted: true,
                    },
                  },
                );
              };

              return (
                <article
                  aria-label={limit.label}
                  className="grid min-w-0 gap-4 p-3 sm:p-4 lg:grid-cols-[minmax(12rem,0.9fr)_minmax(20rem,1.1fr)] lg:items-start"
                  key={limit.id}
                >
                  <div className="min-w-0">
                    <div className="flex flex-wrap items-center gap-2">
                      <h4 className="m-0 text-sm font-medium">{limit.label}</h4>
                      {limit.requires_restart ? <Badge variant="warning">Restart required</Badge> : null}
                      {hard ? <Badge variant="secondary">Read only</Badge> : null}
                    </div>
                    <p className="mb-0 mt-1 text-sm leading-5 text-[var(--fm-text-secondary)]" id={descriptionId}>
                      {limit.description}
                    </p>
                    <p className="mb-0 mt-2 text-xs tabular-nums text-[var(--fm-text-muted)]">
                      Current: {currentDisplay} <span aria-hidden="true">·</span> Default: {defaultDisplay}
                    </p>
                    <p className="mb-0 mt-1 text-xs text-[var(--fm-text-muted)]">
                      Scope: {String(limit.scope).replaceAll("_", " ")}
                    </p>
                  </div>

                  {hard ? (
                    <dl className="m-0 grid grid-cols-2 gap-3 rounded-[var(--fm-radius-field)] bg-[var(--fm-section-bg)] p-3 text-sm">
                      <div>
                        <dt className="text-xs text-[var(--fm-text-muted)]">Threshold</dt>
                        <dd className="mb-0 mt-1 font-medium tabular-nums">{currentDisplay}</dd>
                      </div>
                      <div>
                        <dt className="text-xs text-[var(--fm-text-muted)]">Enforcement</dt>
                        <dd className="mb-0 mt-1 font-medium">{MODE_LABELS[String(limit.enforcement_mode)] ?? String(limit.enforcement_mode).replaceAll("_", " ")}</dd>
                      </div>
                    </dl>
                  ) : (
                    <form className="min-w-0" onSubmit={handleSubmit}>
                      <div className="grid min-w-0 gap-3 sm:grid-cols-[minmax(0,1.1fr)_minmax(10rem,0.9fr)]">
                        <div className="min-w-0">
                          <label className="mb-1 block text-xs font-medium text-[var(--fm-text-secondary)]" htmlFor={fieldId}>
                            Threshold
                          </label>
                          <div className="flex min-w-0 items-center gap-2">
                            <Input
                              aria-describedby={`${descriptionId} ${hintId}${fieldError ? ` ${errorId}` : ""}`}
                              aria-invalid={fieldError ? true : undefined}
                              className="min-w-0"
                              disabled={busy || draft.unlimited}
                              id={fieldId}
                              max={limit.max_value === null ? undefined : limit.max_value / factor}
                              min={limit.min_value === null ? undefined : limit.min_value / factor}
                              onBlur={(event) => {
                                const message = validationMessage(event.currentTarget, limit);
                                setFieldErrors((previous) => ({ ...previous, [limit.id]: message ?? undefined }));
                              }}
                              onChange={(event) => {
                                setDraft(limit, { inputValue: event.currentTarget.value });
                                if (fieldError) {
                                  const message = validationMessage(event.currentTarget, limit);
                                  setFieldErrors((previous) => ({ ...previous, [limit.id]: message ?? undefined }));
                                }
                              }}
                              onInvalid={(event) => {
                                const message = validationMessage(event.currentTarget, limit);
                                setFieldErrors((previous) => ({ ...previous, [limit.id]: message ?? "Enter a valid value." }));
                              }}
                              required={!limit.allows_unlimited || !draft.unlimited}
                              step={String(limit.unit) === "count" ? 1 : "any"}
                              type="number"
                              value={draft.inputValue}
                            />
                            <span className="shrink-0 text-xs text-[var(--fm-text-muted)]">{suffix}</span>
                          </div>
                          <p className="mb-0 mt-1 text-xs text-[var(--fm-text-muted)]" id={hintId}>
                            {limit.min_value === null && limit.max_value === null
                              ? `Enter a value in ${suffix}.`
                              : `Allowed range: ${limit.min_value === null ? "no minimum" : displayLimitValue(limit, limit.min_value)} to ${limit.max_value === null ? "no maximum" : displayLimitValue(limit, limit.max_value)}.`}
                          </p>
                          {limit.allows_unlimited ? (
                            <label className="mt-2 inline-flex items-center gap-2 text-xs text-[var(--fm-text-secondary)]">
                              <input
                                checked={draft.unlimited}
                                className="fm-checkbox"
                                disabled={busy}
                                onChange={(event) => {
                                  setDraft(limit, { unlimited: event.currentTarget.checked });
                                  if (event.currentTarget.checked) {
                                    setFieldErrors((previous) => ({ ...previous, [limit.id]: undefined }));
                                  }
                                }}
                                type="checkbox"
                              />
                              No soft threshold
                            </label>
                          ) : null}
                          {fieldError ? (
                            <p className="mb-0 mt-1 text-xs text-[var(--fm-danger-text)]" id={errorId} role="alert">
                              {fieldError}
                            </p>
                          ) : null}
                        </div>

                        <div className="min-w-0">
                          <label className="mb-1 block text-xs font-medium text-[var(--fm-text-secondary)]" htmlFor={`${fieldId}-mode`}>
                            When exceeded
                          </label>
                          <select
                            className="fm-inspector-input fm-input w-full"
                            aria-describedby={descriptionId}
                            disabled={busy}
                            id={`${fieldId}-mode`}
                            onChange={(event) => setDraft(limit, { enforcementMode: event.currentTarget.value as WorkspaceLimitMode })}
                            value={String(draft.enforcementMode)}
                          >
                            {modeOptions.map((mode) => (
                              <option key={mode} value={mode}>
                                {MODE_LABELS[mode] ?? mode.replaceAll("_", " ")}
                              </option>
                            ))}
                          </select>
                          <p className="mb-0 mt-1 text-xs text-[var(--fm-text-muted)]">
                            Default: {MODE_LABELS[String(limit.default_enforcement_mode)] ?? String(limit.default_enforcement_mode).replaceAll("_", " ")}
                          </p>
                        </div>
                      </div>

                      {serverError ? (
                        <p className="mb-0 mt-2 rounded-md border border-[var(--fm-danger)] px-3 py-2 text-xs text-[var(--fm-danger-text)]" role="alert">
                          {serverError}
                        </p>
                      ) : null}

                      <div className="mt-3 flex flex-wrap items-center justify-between gap-2">
                        <span aria-live="polite" className="text-xs text-[var(--fm-text-muted)]">
                          {draft.accepted ? "Saved" : changed ? "Unsaved changes" : ""}
                        </span>
                        <div className="flex items-center gap-2">
                          <Button
                            disabled={busy || ((isDefault(limit) || (draft.accepted && draftMatchesDefault(draft, limit))) && !changed)}
                            onClick={handleReset}
                            size="sm"
                            type="button"
                            variant="ghost"
                          >
                            Reset
                          </Button>
                          <Button disabled={busy || !changed} size="sm" type="submit" variant="primary">
                            {rowPending ? (
                              "Saving…"
                            ) : (
                              <>
                                <Save aria-hidden="true" size={13} />
                                Save changes
                              </>
                            )}
                          </Button>
                        </div>
                      </div>
                    </form>
                  )}
                </article>
              );
            })}
          </div>
        </section>
      ))}
    </section>
  );
}
