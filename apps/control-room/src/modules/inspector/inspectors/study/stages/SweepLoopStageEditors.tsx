"use client";

import { Plus, Trash2 } from "lucide-react";
import { useMemo, useRef, useState } from "react";

import type {
  StudyPipelineModalFieldRetentionKind,
  StudyPipelineModalFieldRetentionPolicy,
  StudyPipelineSweepAxisGenerator,
  StudyPipelineSweepAxisSnapshot,
  StudyPipelineSweepCombinator,
  StudyPipelineSweepStatePolicy,
} from "@/shared/domain/study/studyStageSource";
import {
  CANONICAL_SWEEP_SI_UNITS,
  displayToSiValue,
  displayUnitsForSiUnit,
  expandSweepAxisGeneratorValuesSi,
  formatDisplayUnitUiLabel,
  MU0_T_PER_APM,
  normalizeWireDisplayUnit,
  siToDisplayValue,
  type SweepExpandedCaseRow,
} from "@/shared/domain/study/sweepLoopModel";
import { Button } from "@/shared/ui/Button";
import { Input } from "@/shared/ui/Input";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/shared/ui/Select";
import { runScopedViewTransition } from "@/shared/utils/scopedViewTransition";
import { useEditableRowKeys } from "@/shared/utils/useEditableRowKeys";

import { SweepCasePreviewTable } from "./SweepCasePreviewTable";
import type { SweepLoopStageDraft } from "./sweepLoopStageDraft";

function formatEditableNumber(value: number): string {
  if (!Number.isFinite(value)) return "";
  return String(Number(value.toPrecision(6)));
}

/**
 * Controlled numeric text input that preserves intermediate editing states
 * like `""`, `"-"`, or `"-300."` without clobbering them to `0`, while staying
 * synchronized when the external value or display unit changes (e.g. Revert).
 */
function AxisNumericTextInput({
  ariaLabel,
  displayValue,
  onCommitDisplayNumber,
}: {
  ariaLabel: string;
  displayValue: number;
  onCommitDisplayNumber: (nextDisplayValue: number) => void;
}) {
  const formattedProp = formatEditableNumber(displayValue);
  const [editing, setEditing] = useState<{
    source: string;
    text: string;
  } | null>(null);

  const inputValue =
    editing && editing.source === formattedProp ? editing.text : formattedProp;

  return (
    <Input
      aria-label={ariaLabel}
      inputMode="decimal"
      type="text"
      value={inputValue}
      onBlur={() => {
        setEditing(null);
      }}
      onChange={(e) => {
        const raw = e.target.value;
        const trimmed = raw.trim();
        const isPartial =
          trimmed === "" ||
          trimmed === "-" ||
          trimmed === "+" ||
          trimmed === "." ||
          trimmed === "-." ||
          trimmed === "+." ||
          /[eE][+-]?$/.test(trimmed);
        if (isPartial) {
          setEditing({ source: formattedProp, text: raw });
          return;
        }
        const parsed = Number(trimmed);
        if (Number.isFinite(parsed)) {
          const nextFormatted = formatEditableNumber(parsed);
          setEditing({ source: nextFormatted, text: raw });
          onCommitDisplayNumber(parsed);
        } else {
          setEditing({ source: formattedProp, text: raw });
        }
      }}
    />
  );
}

/**
 * Controlled comma-separated list input for `explicit_list` axes that stays
 * synchronized with `display_unit`, `si_unit`, and external `Revert`.
 */
function AxisExplicitListInput({
  ariaLabel,
  valuesSi,
  siUnit,
  wireDisplayUnit,
  onCommitValuesSi,
}: {
  ariaLabel: string;
  valuesSi: readonly number[];
  siUnit: string;
  wireDisplayUnit: string;
  onCommitValuesSi: (nextValuesSi: number[]) => void;
}) {
  const formattedProp = useMemo(
    () =>
      valuesSi
        .map((v) =>
          formatEditableNumber(siToDisplayValue(v, siUnit, wireDisplayUnit)),
        )
        .join(", "),
    [siUnit, valuesSi, wireDisplayUnit],
  );
  const [editing, setEditing] = useState<{
    source: string;
    text: string;
  } | null>(null);

  const inputValue =
    editing && editing.source === formattedProp ? editing.text : formattedProp;

  const commitRaw = (raw: string) => {
    const tokens = raw
      .split(",")
      .map((part) => part.trim())
      .filter((part) => part.length > 0);
    if (tokens.length === 0) return;
    const parsed: number[] = [];
    for (const token of tokens) {
      const num = Number(token);
      if (!Number.isFinite(num)) return;
      parsed.push(displayToSiValue(num, siUnit, wireDisplayUnit));
    }
    onCommitValuesSi(parsed);
  };

  return (
    <Input
      aria-label={ariaLabel}
      type="text"
      value={inputValue}
      onBlur={(e) => {
        commitRaw(e.target.value);
        setEditing(null);
      }}
      onChange={(e) => {
        const raw = e.target.value;
        setEditing({ source: formattedProp, text: raw });
      }}
    />
  );
}

function maxAbsMagnitude(values: readonly number[], floor = 1e-6): number {
  let maxAbs = floor;
  for (let i = 0; i < values.length; i += 1) {
    const abs = Math.abs(values[i]!);
    if (Number.isFinite(abs) && abs > maxAbs) {
      maxAbs = abs;
    }
  }
  return maxAbs;
}

function pickUniqueAxisName(
  existingAxes: readonly StudyPipelineSweepAxisSnapshot[],
): string {
  const used = new Set(existingAxes.map((a) => a.name));
  let suffix = existingAxes.length + 1;
  while (used.has(`param_${suffix}`)) {
    suffix += 1;
  }
  return `param_${suffix}`;
}

export function SweepAxesEditor({
  axes,
  onChange,
}: {
  axes: readonly StudyPipelineSweepAxisSnapshot[];
  onChange: (next: StudyPipelineSweepAxisSnapshot[]) => void;
}) {
  const listRef = useRef<HTMLDivElement | null>(null);
  const axisRowKeys = useEditableRowKeys(axes.map((a) => a.name));

  const updateAxis = (
    index: number,
    updater: (axis: StudyPipelineSweepAxisSnapshot) => StudyPipelineSweepAxisSnapshot,
  ) => {
    const next = axes.map((axis, idx) => (idx === index ? updater(axis) : axis));
    onChange(next);
  };

  const handleAddAxis = () => {
    const nextName = pickUniqueAxisName(axes);
    const generator: StudyPipelineSweepAxisGenerator = {
      kind: "linspace",
      start_si: 0,
      stop_si: 100e-3 / MU0_T_PER_APM,
      count: 5,
    };
    const newAxis: StudyPipelineSweepAxisSnapshot = {
      name: nextName,
      target_path: "interactions.zeeman.field_a_per_m[1]",
      generator,
      si_unit: "A/m",
      display_unit: "mT",
      values_si: expandSweepAxisGeneratorValuesSi(generator).values,
    };
    runScopedViewTransition(listRef.current, () => {
      axisRowKeys.append(newAxis.name);
      onChange([...axes, newAxis]);
    });
  };

  const handleRemoveAxis = (index: number) => {
    runScopedViewTransition(listRef.current, () => {
      axisRowKeys.remove(index);
      onChange(axes.filter((_, idx) => idx !== index));
    });
  };

  return (
    <div ref={listRef} className="fm-sweep-axes-editor">
      {axes.map((axis, index) => {
        const wireUnit =
          normalizeWireDisplayUnit(axis.display_unit ?? axis.si_unit) || axis.si_unit;
        const unitUiLabel = formatDisplayUnitUiLabel(wireUnit);
        const unitChoices = displayUnitsForSiUnit(axis.si_unit);
        const cannotRemove = axes.length <= 1;

        const updateGenerator = (nextGenerator: StudyPipelineSweepAxisGenerator) => {
          const expanded = expandSweepAxisGeneratorValuesSi(nextGenerator);
          updateAxis(index, (curr) => ({
            ...curr,
            generator: nextGenerator,
            values_si: expanded.error ? curr.values_si : expanded.values,
          }));
        };

        return (
          <div key={axisRowKeys.keys[index]} className="fm-sweep-axis-card">
            <div className="fm-sweep-axis-card__header">
              <strong className="fm-sweep-axis-card__title">
                Axis {index + 1}: {axis.name || "unnamed"}
              </strong>
              <Button
                aria-label={
                  cannotRemove
                    ? "Cannot remove the only sweep axis"
                    : `Remove axis ${axis.name || index + 1}`
                }
                disabled={cannotRemove}
                size="sm"
                title={
                  cannotRemove
                    ? "At least one sweep axis is required"
                    : `Remove axis ${axis.name || index + 1}`
                }
                type="button"
                variant="ghost"
                onClick={() => handleRemoveAxis(index)}
              >
                <Trash2 aria-hidden="true" size={12} />
              </Button>
            </div>

            <div className="fm-sweep-axis-card__grid">
              <label className="fm-sweep-axis-field">
                <span>Axis ID</span>
                <Input
                  aria-label={`Axis ${index + 1} ID`}
                  value={axis.name}
                  onChange={(e) => {
                    const nextName = e.target.value;
                    axisRowKeys.rename(index, nextName);
                    updateAxis(index, (curr) => ({ ...curr, name: nextName }));
                  }}
                />
              </label>

              <label className="fm-sweep-axis-field">
                <span>Target path</span>
                <Input
                  aria-label={`Axis ${index + 1} target path`}
                  value={axis.target_path}
                  onChange={(e) =>
                    updateAxis(index, (curr) => ({
                      ...curr,
                      target_path: e.target.value,
                    }))
                  }
                />
              </label>

              <div className="fm-sweep-axis-field">
                <span>SI unit</span>
                <Select
                  value={axis.si_unit}
                  onValueChange={(nextSi) => {
                    const nextDisplay = displayUnitsForSiUnit(nextSi)[0] ?? nextSi;
                    updateAxis(index, (curr) => ({
                      ...curr,
                      si_unit: nextSi,
                      display_unit: nextDisplay,
                    }));
                  }}
                >
                  <SelectTrigger aria-label={`Axis ${index + 1} SI unit`}>
                    <SelectValue />
                  </SelectTrigger>
                  <SelectContent>
                    {CANONICAL_SWEEP_SI_UNITS.map((unit) => (
                      <SelectItem key={unit} value={unit}>
                        {unit}
                      </SelectItem>
                    ))}
                  </SelectContent>
                </Select>
              </div>

              <div className="fm-sweep-axis-field">
                <span>Display unit</span>
                <Select
                  value={unitChoices.includes(wireUnit) ? wireUnit : unitChoices[0] ?? axis.si_unit}
                  onValueChange={(nextWireUnit) =>
                    updateAxis(index, (curr) => ({
                      ...curr,
                      display_unit: normalizeWireDisplayUnit(nextWireUnit),
                    }))
                  }
                >
                  <SelectTrigger aria-label={`Axis ${index + 1} display unit`}>
                    <SelectValue />
                  </SelectTrigger>
                  <SelectContent>
                    {unitChoices.map((u) => (
                      <SelectItem key={u} value={u}>
                        {formatDisplayUnitUiLabel(u)}
                      </SelectItem>
                    ))}
                  </SelectContent>
                </Select>
              </div>

              <div className="fm-sweep-axis-field">
                <span>Generator</span>
                <Select
                  value={axis.generator.kind}
                  onValueChange={(value) => {
                    const nextKind = value as StudyPipelineSweepAxisGenerator["kind"];
                    if (nextKind === "linspace") {
                      updateGenerator({
                        kind: "linspace",
                        start_si: axis.values_si[0] ?? 0,
                        stop_si: axis.values_si[axis.values_si.length - 1] ?? 1,
                        count: Math.max(2, axis.values_si.length || 5),
                      });
                    } else if (nextKind === "logspace") {
                      updateGenerator({
                        kind: "logspace",
                        start_si: Math.max(1e-6, Math.abs(axis.values_si[0] ?? 1)),
                        stop_si: Math.max(
                          1e-5,
                          Math.abs(axis.values_si[axis.values_si.length - 1] ?? 10),
                        ),
                        count: Math.max(2, axis.values_si.length || 5),
                      });
                    } else if (nextKind === "symmetric_loop") {
                      const maxAbs = maxAbsMagnitude(axis.values_si, 1e-6);
                      updateGenerator({
                        kind: "symmetric_loop",
                        peak_si: maxAbs,
                        points_per_branch: 11,
                      });
                    } else {
                      updateGenerator({
                        kind: "explicit_list",
                        values_si:
                          axis.values_si.length > 0 ? [...axis.values_si] : [0, 1],
                      });
                    }
                  }}
                >
                  <SelectTrigger aria-label={`Axis ${index + 1} generator`}>
                    <SelectValue />
                  </SelectTrigger>
                  <SelectContent>
                    <SelectItem value="linspace">Linspace</SelectItem>
                    <SelectItem value="logspace">Logspace</SelectItem>
                    <SelectItem value="explicit_list">Explicit list</SelectItem>
                    <SelectItem value="symmetric_loop">Symmetric loop</SelectItem>
                  </SelectContent>
                </Select>
              </div>

              {axis.generator.kind === "linspace" ||
              axis.generator.kind === "logspace" ? (
                <>
                  <label className="fm-sweep-axis-field">
                    <span>Start ({unitUiLabel})</span>
                    <AxisNumericTextInput
                      ariaLabel={`Axis ${index + 1} start`}
                      displayValue={siToDisplayValue(
                        axis.generator.start_si,
                        axis.si_unit,
                        wireUnit,
                      )}
                      onCommitDisplayNumber={(parsed) => {
                        if (
                          axis.generator.kind !== "linspace" &&
                          axis.generator.kind !== "logspace"
                        ) {
                          return;
                        }
                        updateGenerator({
                          ...axis.generator,
                          start_si: displayToSiValue(parsed, axis.si_unit, wireUnit),
                        });
                      }}
                    />
                  </label>
                  <label className="fm-sweep-axis-field">
                    <span>Stop ({unitUiLabel})</span>
                    <AxisNumericTextInput
                      ariaLabel={`Axis ${index + 1} stop`}
                      displayValue={siToDisplayValue(
                        axis.generator.stop_si,
                        axis.si_unit,
                        wireUnit,
                      )}
                      onCommitDisplayNumber={(parsed) => {
                        if (
                          axis.generator.kind !== "linspace" &&
                          axis.generator.kind !== "logspace"
                        ) {
                          return;
                        }
                        updateGenerator({
                          ...axis.generator,
                          stop_si: displayToSiValue(parsed, axis.si_unit, wireUnit),
                        });
                      }}
                    />
                  </label>
                  <label className="fm-sweep-axis-field">
                    <span>Count</span>
                    <Input
                      aria-label={`Axis ${index + 1} count`}
                      min={1}
                      type="number"
                      value={axis.generator.count}
                      onChange={(e) => {
                        const parsed = Number.parseInt(e.target.value, 10);
                        if (!Number.isFinite(parsed)) return;
                        if (
                          axis.generator.kind !== "linspace" &&
                          axis.generator.kind !== "logspace"
                        ) {
                          return;
                        }
                        updateGenerator({
                          ...axis.generator,
                          count: parsed,
                        });
                      }}
                    />
                  </label>
                </>
              ) : null}

              {axis.generator.kind === "symmetric_loop" ? (
                <>
                  <label className="fm-sweep-axis-field">
                    <span>Peak ({unitUiLabel})</span>
                    <AxisNumericTextInput
                      ariaLabel={`Axis ${index + 1} peak`}
                      displayValue={siToDisplayValue(
                        axis.generator.peak_si,
                        axis.si_unit,
                        wireUnit,
                      )}
                      onCommitDisplayNumber={(parsed) => {
                        if (axis.generator.kind !== "symmetric_loop") return;
                        updateGenerator({
                          ...axis.generator,
                          peak_si: displayToSiValue(parsed, axis.si_unit, wireUnit),
                        });
                      }}
                    />
                  </label>
                  <label className="fm-sweep-axis-field">
                    <span>Points / branch</span>
                    <Input
                      aria-label={`Axis ${index + 1} points per branch`}
                      min={2}
                      type="number"
                      value={axis.generator.points_per_branch}
                      onChange={(e) => {
                        const parsed = Number.parseInt(e.target.value, 10);
                        if (!Number.isFinite(parsed)) return;
                        if (axis.generator.kind !== "symmetric_loop") return;
                        updateGenerator({
                          ...axis.generator,
                          points_per_branch: parsed,
                        });
                      }}
                    />
                  </label>
                </>
              ) : null}

              {axis.generator.kind === "explicit_list" ? (
                <label className="fm-sweep-axis-field fm-sweep-axis-field--full">
                  <span>Values ({unitUiLabel}, comma-separated)</span>
                  <AxisExplicitListInput
                    ariaLabel={`Axis ${index + 1} explicit values`}
                    siUnit={axis.si_unit}
                    valuesSi={axis.generator.values_si}
                    wireDisplayUnit={wireUnit}
                    onCommitValuesSi={(valuesSi) => {
                      updateGenerator({
                        kind: "explicit_list",
                        values_si: valuesSi,
                      });
                    }}
                  />
                </label>
              ) : null}
            </div>
          </div>
        );
      })}

      <Button
        size="sm"
        type="button"
        variant="secondary"
        onClick={handleAddAxis}
      >
        <Plus aria-hidden="true" data-icon="inline-start" size={12} />
        Add sweep axis
      </Button>
    </div>
  );
}

/**
 * Memoizes `statePolicy` and `fieldRetention` by primitive fields so editing
 * unrelated loop fields (e.g. `label` or `maxWorkers`) does not force
 * `SweepCasePreviewTable` to recompute `expandSweepCases`.
 */
export function SweepCaseTableSectionHost({
  axes,
  combinator,
  statePolicyKind,
  seedKind,
  seedArtifactId,
  seedContentSha256,
  sequentialPrefixStageId,
  retentionPolicy,
  retentionTopK,
  retentionStride,
  storeEquilibriumM,
  sweepLabel,
  onPreviewCaseIn3D,
}: {
  axes: readonly StudyPipelineSweepAxisSnapshot[];
  combinator: StudyPipelineSweepCombinator;
  statePolicyKind: SweepLoopStageDraft["statePolicyKind"];
  seedKind: SweepLoopStageDraft["seedKind"];
  seedArtifactId: string;
  seedContentSha256: string;
  sequentialPrefixStageId: string;
  retentionPolicy: StudyPipelineModalFieldRetentionKind;
  retentionTopK: number;
  retentionStride: number;
  storeEquilibriumM: boolean;
  sweepLabel: string;
  onPreviewCaseIn3D?: (row: SweepExpandedCaseRow) => void;
}) {
  const statePolicy = useMemo<StudyPipelineSweepStatePolicy>(() => {
    if (statePolicyKind === "independent") {
      return {
        kind: "independent",
        seed:
          seedKind === "pinned_artifact"
            ? {
                kind: "pinned_artifact",
                artifact_id: seedArtifactId,
                content_sha256: seedContentSha256,
              }
            : { kind: "authored_initial_state" },
      };
    }
    if (statePolicyKind === "continuation") {
      return { kind: "continuation", carry_ports: [] };
    }
    return {
      kind: "pipelined_continuation",
      carry_ports: [],
      sequential_prefix_until_stage_id: sequentialPrefixStageId,
    };
  }, [
    seedArtifactId,
    seedContentSha256,
    seedKind,
    sequentialPrefixStageId,
    statePolicyKind,
  ]);

  const fieldRetention = useMemo<StudyPipelineModalFieldRetentionPolicy>(
    () => ({
      policy: retentionPolicy,
      top_k: retentionPolicy === "top_modes" ? retentionTopK : null,
      stride: retentionPolicy === "stride" ? retentionStride : null,
      store_equilibrium_m: storeEquilibriumM,
    }),
    [retentionPolicy, retentionStride, retentionTopK, storeEquilibriumM],
  );

  return (
    <SweepCasePreviewTable
      axes={axes}
      combinator={combinator}
      fieldRetention={fieldRetention}
      statePolicy={statePolicy}
      sweepLabel={sweepLabel}
      onPreviewCaseIn3D={onPreviewCaseIn3D}
    />
  );
}

