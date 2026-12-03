"use client";

import { AlertCircle, Cpu, Lock, Sparkles, Thermometer } from "lucide-react";
import { useId } from "react";

import { Input } from "@/shared/ui/Input";
import { SegmentedControl } from "@/shared/ui/SegmentedControl";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/shared/ui/Select";

import {
  GPU_POLICY_OPTIONS,
  formatGpuBytesToGiB,
  formatGpuShortName,
  formatShortGpuUuid,
  gpuMemoryUsedPercent,
  isGpuDeviceManuallySelectable,
  resolveGpuDeviceBadge,
  validateGpuSelectionDraft,
  type GpuInventoryView,
  type GpuSelectionDraft,
  type GpuSelectionPolicy,
  type GpuSelectorMode,
} from "./gpuSelectionModel";

export interface GpuTargetPickerProps {
  readonly value: GpuSelectionDraft;
  readonly onChange: (next: GpuSelectionDraft) => void;
  readonly inventory: GpuInventoryView | null | undefined;
  readonly loading?: boolean;
  readonly disabled?: boolean;
  readonly currentSessionId?: string | null;
  readonly compact?: boolean;
  readonly showMinVram?: boolean;
  readonly legend?: string;
}

export function GpuTargetPicker({
  value,
  onChange,
  inventory,
  loading = false,
  disabled = false,
  currentSessionId = null,
  compact = false,
  showMinVram = true,
  legend = "GPU target",
}: GpuTargetPickerProps) {
  const groupId = useId();
  const errorId = `${groupId}-error`;
  const vramInputId = `${groupId}-vram`;
  const devices = inventory?.devices ?? [];
  const recommendedUuid = inventory?.recommended_gpu_uuid ?? null;
  const validationError = validateGpuSelectionDraft(value, inventory, currentSessionId);

  const handleSelectorChange = (nextSelector: GpuSelectorMode) => {
    if (disabled) return;
    if (nextSelector === "any_compatible") {
      onChange({ ...value, selector: "any_compatible", deviceUuids: [] });
      return;
    }
    if (nextSelector === "required") {
      const existing = value.deviceUuids.find((uuid) => {
        const dev = devices.find((d) => d.uuid === uuid);
        return dev ? isGpuDeviceManuallySelectable(dev, currentSessionId) : false;
      });
      const fallback =
        existing ??
        (recommendedUuid &&
        devices.some(
          (d) =>
            d.uuid === recommendedUuid &&
            isGpuDeviceManuallySelectable(d, currentSessionId),
        )
          ? recommendedUuid
          : devices.find((d) => isGpuDeviceManuallySelectable(d, currentSessionId))?.uuid);
      onChange({
        ...value,
        selector: "required",
        deviceUuids: fallback ? [fallback] : [],
      });
      return;
    }
    // allow_list: keep existing selectable UUIDs or seed with all compatible selectable GPUs
    const existing = value.deviceUuids.filter((uuid) => {
      const dev = devices.find((d) => d.uuid === uuid);
      return dev ? isGpuDeviceManuallySelectable(dev, currentSessionId) : false;
    });
    const seeded =
      existing.length > 0
        ? existing
        : devices
            .filter((d) => isGpuDeviceManuallySelectable(d, currentSessionId))
            .map((d) => d.uuid);
    onChange({ ...value, selector: "allow_list", deviceUuids: seeded });
  };

  const handleToggleDevice = (uuid: string) => {
    if (disabled) return;
    if (value.selector === "required") {
      onChange({ ...value, deviceUuids: [uuid] });
      return;
    }
    if (value.selector === "allow_list") {
      const exists = value.deviceUuids.includes(uuid);
      const next = exists
        ? value.deviceUuids.filter((item) => item !== uuid)
        : [...value.deviceUuids, uuid];
      onChange({ ...value, deviceUuids: next });
    }
  };

  const compiledTargets = inventory?.compiled_cuda_architectures ?? [];

  return (
    <div className="fm-gpu-picker" data-testid="gpu-target-picker">
      <fieldset
        className="fm-gpu-picker__fieldset"
        aria-invalid={validationError ? "true" : "false"}
        aria-describedby={validationError ? errorId : undefined}
        disabled={disabled}
      >
        <div className="fm-gpu-picker__header">
          <legend className="fm-gpu-picker__legend">{legend}</legend>
          {compiledTargets.length > 0 ? (
            <span
              className="fm-gpu-picker__arch-pill"
              title={`Compiled CUDA architecture targets: ${compiledTargets.join(", ")}`}
            >
              CUDA {compiledTargets.join(", ")}
            </span>
          ) : null}
        </div>

        <SegmentedControl
          aria-label="GPU selection mode"
          disabled={disabled}
          options={[
            { label: "Auto (Smart)", value: "any_compatible" },
            { label: "Specific GPU", value: "required" },
            { label: "GPU Pool", value: "allow_list" },
          ]}
          value={value.selector}
          onValueChange={(next) => handleSelectorChange(next as GpuSelectorMode)}
        />

        {value.selector !== "required" ? (
          <div className="fm-gpu-picker__controls">
            <div className="fm-gpu-picker__control-field">
              <label className="fm-gpu-picker__control-label" htmlFor={`${groupId}-policy`}>
                Selection strategy
              </label>
              <Select
                disabled={disabled}
                value={value.selectionPolicy}
                onValueChange={(next) =>
                  onChange({ ...value, selectionPolicy: next as GpuSelectionPolicy })
                }
              >
                <SelectTrigger id={`${groupId}-policy`} aria-label="GPU selection strategy">
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  {GPU_POLICY_OPTIONS.map((option) => (
                    <SelectItem key={option.value} value={option.value}>
                      {option.label}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            </div>
            {showMinVram ? (
              <div className="fm-gpu-picker__control-field">
                <label className="fm-gpu-picker__control-label" htmlFor={vramInputId}>
                  Min VRAM (GiB)
                </label>
                <Input
                  id={vramInputId}
                  inputMode="decimal"
                  placeholder="Any"
                  disabled={disabled}
                  value={value.minVramGiB}
                  onChange={(event) =>
                    onChange({ ...value, minVramGiB: event.target.value })
                  }
                />
              </div>
            ) : null}
          </div>
        ) : null}

        {inventory?.recommendation_reason && value.selector === "any_compatible" ? (
          <div className="fm-gpu-picker__recommendation" role="status" aria-live="polite">
            <Sparkles size={14} className="fm-gpu-picker__recommendation-icon" aria-hidden="true" />
            <span>{inventory.recommendation_reason}</span>
          </div>
        ) : null}

        {loading && devices.length === 0 ? (
          <div className="fm-gpu-picker__empty" role="status">
            Probing host NVIDIA GPUs…
          </div>
        ) : devices.length === 0 ? (
          <div className="fm-gpu-picker__empty" role="status">
            {inventory?.reason ?? "No NVIDIA CUDA GPUs detected on this host."}
          </div>
        ) : (
          <div className="fm-gpu-picker__grid">
            {devices.map((device) => {
              const badge = resolveGpuDeviceBadge(device, recommendedUuid, currentSessionId);
              const selectable = isGpuDeviceManuallySelectable(device, currentSessionId);
              const isInteractive = value.selector !== "any_compatible";
              const isChecked =
                value.selector === "any_compatible"
                  ? device.uuid === recommendedUuid
                  : value.deviceUuids.includes(device.uuid);
              const usedPct = gpuMemoryUsedPercent(device);
              const pressure = !device.arch_compatible
                ? "err"
                : usedPct >= 85
                  ? "high"
                  : "ok";
              const cardDisabled = disabled || (isInteractive && !selectable);

              return (
                <label
                  key={device.uuid}
                  className="fm-gpu-card"
                  data-gpu-uuid={device.uuid}
                  data-selected={isChecked ? "true" : undefined}
                  data-readonly={!isInteractive ? "true" : undefined}
                  data-disabled={cardDisabled ? "true" : undefined}
                  title={
                    !device.arch_compatible
                      ? device.arch_compatibility_reason ?? device.eligibility_reason
                      : `${device.name} (${device.uuid})`
                  }
                >
                  {isInteractive ? (
                    <input
                      className="fm-gpu-card__input"
                      type={value.selector === "required" ? "radio" : "checkbox"}
                      name={`${groupId}-gpu-choice`}
                      value={device.uuid}
                      checked={isChecked}
                      disabled={cardDisabled}
                      onChange={() => handleToggleDevice(device.uuid)}
                    />
                  ) : null}

                  <div className="fm-gpu-card__top">
                    <span className="fm-gpu-card__title-group">
                      <span className="fm-gpu-card__index">GPU {device.host_index}</span>
                      <span className="fm-gpu-card__name">
                        {formatGpuShortName(device.name)}
                      </span>
                    </span>
                    <span className="fm-gpu-card__badge" data-tone={badge.tone}>
                      {device.reservation ? (
                        <Lock
                          size={10}
                          style={{ display: "inline", marginRight: 3, verticalAlign: "-1px" }}
                          aria-hidden="true"
                        />
                      ) : null}
                      {badge.label}
                    </span>
                  </div>

                  <div className="fm-gpu-card__meter-row">
                    <div className="fm-gpu-card__meter-labels">
                      <span>
                        {formatGpuBytesToGiB(device.memory_free_bytes)} free /{" "}
                        {formatGpuBytesToGiB(device.memory_total_bytes)}
                      </span>
                      <span>{Math.round(device.utilization_gpu_percent)}% load</span>
                    </div>
                    <div className="fm-gpu-card__meter-track" aria-hidden="true">
                      <div
                        className="fm-gpu-card__meter-fill"
                        data-pressure={pressure}
                        style={{ width: `${Math.round(usedPct)}%` }}
                      />
                    </div>
                  </div>

                  {!compact ? (
                    <div className="fm-gpu-card__meta">
                      <span>
                        <Cpu
                          size={10}
                          style={{ display: "inline", marginRight: 3, verticalAlign: "-1px" }}
                          aria-hidden="true"
                        />
                        sm_{device.compute_capability_major}
                        {device.compute_capability_minor}
                      </span>
                      {device.temperature_c != null ? (
                        <span>
                          <Thermometer
                            size={10}
                            style={{ display: "inline", marginRight: 2, verticalAlign: "-1px" }}
                            aria-hidden="true"
                          />
                          {Math.round(device.temperature_c)}°C
                        </span>
                      ) : null}
                      <span>{formatShortGpuUuid(device.uuid)}</span>
                    </div>
                  ) : null}

                  {!device.arch_compatible || device.eligibility !== "available" ? (
                    <div
                      className="fm-gpu-card__reason"
                      data-tone={!device.arch_compatible ? "err" : undefined}
                    >
                      {device.arch_compatibility_reason ?? device.eligibility_reason}
                    </div>
                  ) : null}
                </label>
              );
            })}
          </div>
        )}

        {validationError ? (
          <div id={errorId} className="fm-gpu-picker__error" role="alert">
            <AlertCircle size={14} aria-hidden="true" style={{ flexShrink: 0, marginTop: 1 }} />
            <span>{validationError}</span>
          </div>
        ) : null}
      </fieldset>
    </div>
  );
}
