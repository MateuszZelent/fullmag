"use client";

import { Lock, Unlock, Zap } from "lucide-react";
import { useId } from "react";

import { Button } from "@/shared/ui/Button";

import {
  formatGpuShortName,
  formatShortGpuUuid,
  type GpuAllocationMode,
  type GpuReservationInfo,
} from "./gpuSelectionModel";

export interface GpuAllocationModeControlProps {
  readonly mode: GpuAllocationMode;
  readonly onModeChange: (mode: GpuAllocationMode) => void;
  readonly disabled?: boolean;
  readonly activeReservation?: GpuReservationInfo | null;
  readonly busy?: boolean;
  readonly onReserveNow?: () => void;
  readonly onReleaseNow?: () => void;
  readonly legend?: string;
}

export function GpuAllocationModeControl({
  mode,
  onModeChange,
  disabled = false,
  activeReservation = null,
  busy = false,
  onReserveNow,
  onReleaseNow,
  legend = "GPU allocation timing",
}: GpuAllocationModeControlProps) {
  const groupId = useId();

  return (
    <div className="fm-gpu-alloc" data-testid="gpu-allocation-mode">
      <fieldset className="fm-gpu-picker__fieldset" disabled={disabled || busy}>
        <legend className="fm-gpu-picker__legend">{legend}</legend>
        <div className="fm-gpu-alloc__grid">
          <label
            className="fm-gpu-alloc__tile"
            data-selected={mode === "on_compute" ? "true" : undefined}
            data-disabled={disabled || busy ? "true" : undefined}
          >
            <input
              className="fm-gpu-card__input"
              type="radio"
              name={`${groupId}-alloc`}
              value="on_compute"
              checked={mode === "on_compute"}
              disabled={disabled || busy}
              onChange={() => onModeChange("on_compute")}
            />
            <span className="fm-gpu-alloc__title">
              <Zap size={13} aria-hidden="true" />
              Select at Compute (Recommended)
            </span>
            <span className="fm-gpu-alloc__desc">
              Picks the best compatible free GPU right when a solve starts, keeping GPUs
              free while editing geometry.
            </span>
          </label>

          <label
            className="fm-gpu-alloc__tile"
            data-selected={mode === "session_reserved" ? "true" : undefined}
            data-disabled={disabled || busy ? "true" : undefined}
          >
            <input
              className="fm-gpu-card__input"
              type="radio"
              name={`${groupId}-alloc`}
              value="session_reserved"
              checked={mode === "session_reserved"}
              disabled={disabled || busy}
              onChange={() => onModeChange("session_reserved")}
            />
            <span className="fm-gpu-alloc__title">
              <Lock size={13} aria-hidden="true" />
              Reserve for Session
            </span>
            <span className="fm-gpu-alloc__desc">
              Holds an exclusive lease on one compatible GPU for this session so other
              runs cannot claim it.
            </span>
          </label>
        </div>
      </fieldset>

      {activeReservation ? (
        <div className="fm-gpu-alloc__lease" role="status" aria-live="polite">
          <div className="fm-gpu-alloc__lease-info">
            <Lock size={13} aria-hidden="true" />
            <span>
              <strong>{formatGpuShortName(activeReservation.gpu_name)}</strong> reserved (
              <code>{formatShortGpuUuid(activeReservation.gpu_uuid)}</code>)
            </span>
          </div>
          {onReleaseNow ? (
            <Button
              type="button"
              size="sm"
              variant="secondary"
              disabled={busy}
              onClick={onReleaseNow}
            >
              <Unlock size={12} aria-hidden="true" />
              Release GPU
            </Button>
          ) : null}
        </div>
      ) : onReserveNow && mode === "session_reserved" ? (
        <div className="fm-gpu-alloc__lease-actions">
          <Button
            type="button"
            size="sm"
            variant="secondary"
            disabled={disabled || busy}
            onClick={onReserveNow}
          >
            <Lock size={12} aria-hidden="true" />
            {busy ? "Reserving…" : "Reserve GPU now"}
          </Button>
        </div>
      ) : null}
    </div>
  );
}
