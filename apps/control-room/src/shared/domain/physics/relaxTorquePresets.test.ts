import { describe, expect, it } from "vitest";

import {
  CUSTOM_RELAX_TORQUE_PRESET_ID,
  formatRelaxTorquePair,
  RELAX_TORQUE_PRESETS,
  relaxTorqueCaution,
  relaxTorquePresetId,
} from "./relaxTorquePresets";
import { DEFAULT_RELAX_TORQUE_APM } from "./torqueUnits";

describe("relaxTorquePresets", () => {
  it("orders the presets from loose to strict", () => {
    const values = RELAX_TORQUE_PRESETS.map((preset) => preset.thresholdApm);
    expect(values).toEqual([...values].sort((a, b) => b - a));
  });

  it("recognizes every preset after a text round trip", () => {
    for (const preset of RELAX_TORQUE_PRESETS) {
      expect(relaxTorquePresetId(Number(String(preset.thresholdApm)))).toBe(preset.id);
    }
    expect(relaxTorquePresetId(DEFAULT_RELAX_TORQUE_APM)).toBe("medium");
  });

  it("keeps other stored thresholds, including the former default, as custom", () => {
    for (const value of [1e-4, 0.8, 100, 0, Number.NaN]) {
      expect(relaxTorquePresetId(value)).toBe(CUSTOM_RELAX_TORQUE_PRESET_ID);
    }
  });

  it("formats both units", () => {
    expect(formatRelaxTorquePair(DEFAULT_RELAX_TORQUE_APM)).toBe("0.796 A/m · 1e-6 T");
    expect(formatRelaxTorquePair(3e-3)).toBe("0.003 A/m · 3.8e-9 T");
  });

  it("cautions about strict thresholds earlier in single precision", () => {
    expect(relaxTorqueCaution(DEFAULT_RELAX_TORQUE_APM, "single")).toBeNull();
    expect(relaxTorqueCaution(0.08, "double")).toBeNull();
    expect(relaxTorqueCaution(0.08, "single")).not.toBeNull();
    expect(relaxTorqueCaution(3e-3, "double")).not.toBeNull();
  });
});
