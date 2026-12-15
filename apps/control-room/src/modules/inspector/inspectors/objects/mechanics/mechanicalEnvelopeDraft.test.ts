import { describe, expect, it } from "vitest";

import { validateElectricBc } from "@/shared/domain/physics/electricBcAuthoring";
import {
  defaultAcousticDrive, type TimeEnvelopeIR, validateTimeEnvelope,
} from "@/shared/domain/physics/mechanicsAuthoring";

import { buildAcousticDriveFromDraft, hydrateAcousticDriveDraft } from "./acousticDriveDraft";
import { buildElectricBcFromDraft, hydrateElectricBcDraft } from "./electricBcDraft";

const linear = {
  kind: "piecewise_linear",
  points: [{ time_s: -2e-12, value: 0.1 }, { time_s: 9e-9, value: -2 }],
} as const;
const table = {
  kind: "tabulated", artifact_ref: "inputs/IDT.csv", interpolation: "previous",
  extrapolation: "hold", bandwidth_hz: 4e9,
} as const;

function drafts(envelope: TimeEnvelopeIR) {
  const drive = defaultAcousticDrive("idt_surface_traction", [], "film");
  if (drive.kind !== "idt_surface_traction") throw new Error("Missing transducer");
  const acoustic = hydrateAcousticDriveDraft({ ...drive, envelope }, false);
  const electric = hydrateElectricBcDraft({
    kind: "dirichlet_potential", voltage_v: 1.1, surface: "film:z+", envelope,
  }, 0, false);
  return { acoustic, electric };
}

describe("time envelopes shared by acoustic and electrical drives", () => {
  it.each([linear, table])("edits and restores $kind without losing SI samples", (envelope) => {
    const { acoustic, electric } = drafts(envelope);
    expect(acoustic.envelopeKind).toBe(envelope.kind);
    expect(electric.envelopeKind).toBe(envelope.kind);
    expect(buildAcousticDriveFromDraft(acoustic)).toMatchObject({ envelope });
    expect(buildElectricBcFromDraft(electric)).toMatchObject({ envelope });
  });

  it("writes ordered time_s samples and rejects repeated, malformed and non-finite rows", () => {
    const { acoustic, electric } = drafts(linear);
    const edited = buildAcousticDriveFromDraft({ ...acoustic, samplePairs: "0 1\n2.5e-9 -0.5" });
    expect(edited).toMatchObject({ envelope: {
      kind: "piecewise_linear", points: [{ time_s: 0, value: 1 }, { time_s: 2.5e-9, value: -0.5 }],
    } });
    for (const samplePairs of ["0 1\n0 2", "0 1\n-1 0", "0 1\n2 NaN", "0 1\n5", "0 1\n5 2 0"]) {
      const bad = buildElectricBcFromDraft({ ...electric, samplePairs });
      expect(validateElectricBc(bad)).toMatch(/time|sample|finite/i);
    }
  });

  it("checks interpolation, extrapolation and optional bandwidth", () => {
    const { acoustic } = drafts(table);
    const changed = buildAcousticDriveFromDraft({
      ...acoustic, sampleRef: "inputs/other.json", sampleInterpolation: "linear", sampleExtrapolation: "zero",
      sampleBandwidthHz: "",
    });
    if (changed.kind !== "idt_surface_traction") throw new Error("Unexpected drive");
    expect(changed.envelope).toEqual({ kind: "tabulated", artifact_ref: "inputs/other.json",
      interpolation: "linear", extrapolation: "zero" });
    for (const bad of [{ bandwidth_hz: -1 }, { interpolation: "spline" }, { extrapolation: "repeat" }]) {
      expect(validateTimeEnvelope({ ...table, ...bad })).toBeTruthy();
    }
  });
});
