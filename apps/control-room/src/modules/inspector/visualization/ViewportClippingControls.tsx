"use client";

import { useState, useSyncExternalStore } from "react";
import type { VisualizationStatePatch } from "@/kernel/api/apiTypes";
import { useKernel } from "@/kernel/KernelContext";
import { createCommandContext } from "@/kernel/commands/commandContext";
import type { useVisualizationStateResource } from "@/kernel/visualization/useVisualizationStateResource";
import { RIBBON_VISUALIZATION_PATCH_STATE_COMMAND, visualizationStateCommandInput } from "@/modules/ribbon/public";
import { Slider } from "@/shared/ui/Slider";
import { Switch } from "@/shared/ui/Switch";
import { FieldRow } from "../primitives/FieldRow";
import { FormField } from "../primitives/FormField";

type ClipPatch = NonNullable<VisualizationStatePatch["clip"]>;

export interface ViewportClippingSectionProps {
  readonly enabled: boolean;
  readonly axis: "x" | "y" | "z";
  readonly positionPercent: number;
  readonly flipped: boolean;
  readonly disabled?: boolean;
  readonly hintText?: string;
  readonly statusText?: string;
  readonly errorMessages?: readonly string[];
  readonly onChange: (patch: {
    enabled?: boolean;
    axis?: "x" | "y" | "z";
    position_percent?: number;
    flipped?: boolean;
  }) => void;
}

/**
 * Pure modular section-clipping inspector shared by the live 3D Viewport and
 * constrained Analyze 3D visualizations.
 */
export function ViewportClippingSection({
  enabled,
  axis,
  positionPercent,
  flipped,
  disabled = false,
  hintText = "Global workspace section. Position is relative to workspace bounds. It clips geometry and displayed fields without changing samples or running a new solve.",
  statusText,
  errorMessages = [],
  onChange,
}: ViewportClippingSectionProps) {
  const [draft, setDraft] = useState<number | null>(null);
  const effectivePosition = draft ?? positionPercent;

  return (
    <div className="fm-viewport-clipping">
      <p className="fm-inspector-field__hint">{hintText}</p>
      <FieldRow
        label="Section enabled"
        value={
          <Switch
            aria-label="Section enabled"
            checked={enabled}
            disabled={disabled}
            onCheckedChange={(nextEnabled) => onChange({ enabled: nextEnabled })}
          />
        }
      />
      <FormField
        disabled={disabled}
        label="Section axis"
        type="select"
        value={axis}
        onChange={(event) =>
          onChange({ axis: event.target.value as "x" | "y" | "z", enabled: true })
        }
      >
        <option value="x">X normal · YZ plane</option>
        <option value="y">Y normal · XZ plane</option>
        <option value="z">Z normal · XY plane</option>
      </FormField>
      <FieldRow label="Section position" value={effectivePosition.toFixed(1)} unit="%" />
      <Slider
        aria-label="Section position"
        disabled={disabled}
        max={100}
        min={0}
        step={0.5}
        value={[effectivePosition]}
        valueText={(v) => `${v.toFixed(1)}%`}
        onValueChange={([value]) => {
          if (Number.isFinite(value)) setDraft(value);
        }}
        onValueCommit={([value]) => {
          if (Number.isFinite(value) && value >= 0 && value <= 100) {
            onChange({ position_percent: value, enabled: true });
          }
          setDraft(null);
        }}
      />
      <FieldRow
        label="Flip section side"
        value={
          <Switch
            aria-label="Flip section side"
            checked={flipped}
            disabled={disabled}
            onCheckedChange={(nextFlipped) => onChange({ flipped: nextFlipped })}
          />
        }
      />
      {statusText ? <p role="status">{statusText}</p> : null}
      {errorMessages.map((msg) => (
        <p key={msg} role="alert">{msg}</p>
      ))}
    </div>
  );
}

/** The panel owns one global resource subscription; this child owns only a slider gesture. */
export function ViewportClippingControls({ resource, ownerKey }: {
  resource: ReturnType<typeof useVisualizationStateResource>;
  ownerKey: string;
}) {
  const kernel = useKernel();
  const version = useSyncExternalStore(
    (listener) => kernel.commands.subscribe(listener),
    () => kernel.commands.getVersion(),
    () => -1,
  );
  const [error, setError] = useState<{ owner: string; message: string } | null>(null);
  const clip = (resource.optimisticData ?? resource.data)?.clip;
  const context = createCommandContext("inspector", kernel, { sourceDetail: "viewport-global-section" });
  const available = Boolean(clip) && version >= 0 && kernel.commands.isEnabled(RIBBON_VISUALIZATION_PATCH_STATE_COMMAND, context);
  const sync = kernel.visualizationSync.getSnapshot();
  const pending = Boolean(sync.pendingPatch?.clip || sync.inflightPatch?.clip);
  const apply = async (patch: ClipPatch) => {
    const result = await kernel.commands.execute(RIBBON_VISUALIZATION_PATCH_STATE_COMMAND,
      createCommandContext("inspector", kernel, { sourceDetail: "viewport-global-section" }), visualizationStateCommandInput({ clip: patch }));
    setError(result.status === "failed" ? { owner: ownerKey, message: result.message ?? "Section command failed." } : null);
  };
  const errors: string[] = [];
  if (error?.owner === ownerKey) errors.push(error.message);
  if (sync.error) errors.push(`Global visualization sync: ${sync.error.message}`);
  if (resource.error || resource.refreshError) {
    errors.push(`Section state: ${(resource.error ?? resource.refreshError)?.message}`);
  }
  return (
    <ViewportClippingSection
      axis={(clip?.axis as "x" | "y" | "z" | undefined) ?? "z"}
      disabled={!available}
      enabled={clip?.enabled ?? false}
      errorMessages={errors}
      flipped={clip?.flipped ?? false}
      positionPercent={clip?.position_percent ?? 50}
      statusText={
        !available
          ? "Shared section state or command is unavailable."
          : pending
            ? "Saving global section…"
            : "Shared with the viewport and ribbon."
      }
      onChange={(patch) => {
        void apply(patch);
      }}
    />
  );
}
