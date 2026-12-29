"use client";

import { useRef, useState } from "react";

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

const UNSET = "unset";

/** Presets write their numeric threshold. Custom editing can start with an empty value. */
export function RelaxTorquePresetSelect({
  allowUnset = false,
  onCustom,
  onChange,
  thresholdApm,
}: {
  allowUnset?: boolean;
  onCustom: () => void;
  onChange: (thresholdApm: number | null) => void;
  thresholdApm: number | null;
}) {
  const [custom, setCustom] = useState(false);
  const customRequested = useRef(false);
  const selected = custom ? CUSTOM_RELAX_TORQUE_PRESET_ID
    : thresholdApm === null ? UNSET : relaxTorquePresetId(thresholdApm);
  return (
    <Select
      value={selected}
      onValueChange={(id) => {
        if (id === CUSTOM_RELAX_TORQUE_PRESET_ID) {
          setCustom(true);
          customRequested.current = true;
          return;
        }
        setCustom(false);
        if (id === UNSET) onChange(null);
        else {
          const preset = RELAX_TORQUE_PRESETS.find((candidate) => candidate.id === id);
          if (preset) onChange(preset.thresholdApm);
        }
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
          customRequested.current = false;
          event.preventDefault();
          onCustom();
        }}
      >
        {allowUnset && <SelectItem value={UNSET}>Not set</SelectItem>}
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
