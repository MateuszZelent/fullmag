"use client";

import { useRef } from "react";

import {
  CUSTOM_RELAX_TORQUE_PRESET_ID,
  formatRelaxTorquePair,
  RELAX_TORQUE_PRESETS,
  relaxTorquePresetId,
} from "@/shared/domain/physics/relaxTorquePresets";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/shared/ui/Select";

/** The preset is derived from the threshold, so both controls always agree. */
export function RelaxTorquePresetSelect({
  onCustom,
  onChange,
  thresholdApm,
}: {
  onCustom: () => void;
  onChange: (thresholdApm: number) => void;
  thresholdApm: number;
}) {
  const customRequested = useRef(false);
  return (
    <Select
      value={relaxTorquePresetId(thresholdApm)}
      onValueChange={(id) => {
        const preset = RELAX_TORQUE_PRESETS.find((candidate) => candidate.id === id);
        if (preset) onChange(preset.thresholdApm);
        else customRequested.current = true;
      }}
    >
      <SelectTrigger aria-label="Relaxation strength">
        <SelectValue />
      </SelectTrigger>
      <SelectContent
        align="end"
        position="popper"
        onCloseAutoFocus={(event) => {
          if (!customRequested.current) return;
          // Closing returns focus to the trigger. Move it to the value instead.
          customRequested.current = false;
          event.preventDefault();
          onCustom();
        }}
      >
        {RELAX_TORQUE_PRESETS.map((preset) => (
          <SelectItem key={preset.id} value={preset.id}>
            {preset.label} ({formatRelaxTorquePair(preset.thresholdApm)})
          </SelectItem>
        ))}
        <SelectItem value={CUSTOM_RELAX_TORQUE_PRESET_ID}>Custom</SelectItem>
      </SelectContent>
    </Select>
  );
}
