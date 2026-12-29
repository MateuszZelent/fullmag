export const SKYRMION_REPORT_SCHEMA = "fullmag.skyrmion.v1";
export const SKYRMION_MAX_SAMPLES = 100_000;
export const SKYRMION_MAX_FILE_BYTES = 32 * 1024 * 1024;

const STATUSES = ["ok", "topology_lost", "under_resolved", "invalid"] as const;
export type SkyrmionStatus = (typeof STATUSES)[number];

export interface SkyrmionSample {
  readonly time_s: number;
  readonly q: number | null;
  readonly x_m: number | null;
  readonly y_m: number | null;
  readonly vx_m_s: number | null;
  readonly vy_m_s: number | null;
  readonly energy_J: number | null;
  readonly status: SkyrmionStatus;
}

export interface SkyrmionReport {
  readonly schema: typeof SKYRMION_REPORT_SCHEMA;
  readonly source: string;
  readonly layer: number;
  readonly samples: readonly SkyrmionSample[];
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function finiteNumber(value: unknown): value is number {
  return typeof value === "number" && Number.isFinite(value);
}

function nullableNumber(value: unknown, field: string, row: number): number | null {
  if (value === null || finiteNumber(value)) return value;
  throw new Error(`Sample ${row}: ${field} must be a finite number or null.`);
}

/** Read the portable report without interpreting missing measurements as zero. */
export function parseSkyrmionReport(text: string): SkyrmionReport {
  let raw: unknown;
  try {
    raw = JSON.parse(text);
  } catch {
    throw new Error("The file is not valid JSON.");
  }
  if (!isRecord(raw) || raw.schema !== SKYRMION_REPORT_SCHEMA) {
    throw new Error(`Expected a ${SKYRMION_REPORT_SCHEMA} report.`);
  }
  if (typeof raw.source !== "string" || !raw.source.trim()) {
    throw new Error("The report must include a source.");
  }
  if (!Number.isSafeInteger(raw.layer) || (raw.layer as number) < 0) {
    throw new Error("The layer must be a non-negative integer.");
  }
  if (!Array.isArray(raw.samples) || raw.samples.length === 0) {
    throw new Error("The report must contain at least one sample.");
  }
  if (raw.samples.length > SKYRMION_MAX_SAMPLES) {
    throw new Error(`The report exceeds the limit of ${SKYRMION_MAX_SAMPLES.toLocaleString("en-US")} samples.`);
  }

  let previousTime = Number.NEGATIVE_INFINITY;
  const samples = raw.samples.map((sample: unknown, index: number): SkyrmionSample => {
    const row = index + 1;
    if (!isRecord(sample)) throw new Error(`Sample ${row} must be an object.`);
    if (!finiteNumber(sample.time_s) || sample.time_s <= previousTime) {
      throw new Error(`Sample ${row}: time_s must be finite and strictly increasing.`);
    }
    previousTime = sample.time_s;
    if (typeof sample.status !== "string" || !STATUSES.includes(sample.status as SkyrmionStatus)) {
      throw new Error(`Sample ${row}: unrecognized tracking status.`);
    }
    return {
      time_s: sample.time_s,
      q: nullableNumber(sample.q, "q", row),
      x_m: nullableNumber(sample.x_m, "x_m", row),
      y_m: nullableNumber(sample.y_m, "y_m", row),
      vx_m_s: nullableNumber(sample.vx_m_s, "vx_m_s", row),
      vy_m_s: nullableNumber(sample.vy_m_s, "vy_m_s", row),
      energy_J: nullableNumber(sample.energy_J, "energy_J", row),
      status: sample.status as SkyrmionStatus,
    };
  });

  return { schema: SKYRMION_REPORT_SCHEMA, source: raw.source.trim(), layer: raw.layer as number, samples };
}

export type SkyrmionView = "charge" | "trajectory" | "position" | "displacement" | "velocity" | "energy";

export const SKYRMION_VIEWS: readonly { readonly id: SkyrmionView; readonly label: string }[] = [
  { id: "charge", label: "Charge" },
  { id: "trajectory", label: "x–y trajectory" },
  { id: "position", label: "Position" },
  { id: "displacement", label: "Displacement" },
  { id: "velocity", label: "Velocity" },
  { id: "energy", label: "Energy" },
];
