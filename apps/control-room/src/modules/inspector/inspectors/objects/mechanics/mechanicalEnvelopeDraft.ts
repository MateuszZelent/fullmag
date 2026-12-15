import type { TimeEnvelopeIR } from "@/shared/domain/physics/mechanicsAuthoring";

export interface MechanicalSamples {
  readonly samplePairs: string;
  readonly sampleRef: string;
  readonly sampleInterpolation: string;
  readonly sampleExtrapolation: string;
  readonly sampleBandwidthHz: string;
}

export function sampleDraft(envelope: TimeEnvelopeIR | undefined): MechanicalSamples {
  const table = envelope?.kind === "tabulated" ? envelope : null;
  return {
    samplePairs: envelope?.kind === "piecewise_linear"
      ? envelope.points.map((row) => [row.time_s, row.value].join(" ")).join("\n")
      : "0 0\n1e-9 1",
    sampleRef: table?.artifact_ref ?? "",
    sampleInterpolation: table?.interpolation ?? "linear",
    sampleExtrapolation: table?.extrapolation ?? "error",
    sampleBandwidthHz: table?.bandwidth_hz == null ? "" : String(table.bandwidth_hz),
  };
}

export function sampledEnvelope(draft: MechanicalSamples, kind: "piecewise_linear" | "tabulated"): TimeEnvelopeIR {
  if (kind === "piecewise_linear") {
    const rows = draft.samplePairs.split(/\r?\n/).map((line) => line.trim()).filter(Boolean);
    return {
      kind,
      points: rows.map((line) => {
        const parts = line.split(/\s+/);
        // Keep malformed input invalid until the user completes the row.
        return { time_s: Number(parts[0]), value: parts.length === 2 ? Number(parts[1]) : NaN };
      }),
    };
  }
  return {
    kind,
    artifact_ref: draft.sampleRef.trim(),
    interpolation: draft.sampleInterpolation,
    extrapolation: draft.sampleExtrapolation,
    ...(draft.sampleBandwidthHz.trim() ? { bandwidth_hz: Number(draft.sampleBandwidthHz) } : {}),
  };
}
