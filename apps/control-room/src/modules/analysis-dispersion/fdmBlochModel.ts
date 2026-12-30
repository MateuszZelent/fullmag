import type { ActiveResultFieldRef, AnalysisSource } from "@/kernel/analysis";
import type { FdmBlochRequest, FdmBlochResult } from "@/kernel/api/apiTypes";
import type { DecodedFieldVector } from "@/kernel/api/codecs/types";
import type {
  BlochDispersionModePoint,
  NativeBlochDispersionPayload,
} from "@/shared/domain/analysis/blochDispersionLoader";
import { computeBlochPathCoordinatesRadPerUm } from "@/shared/domain/analysis/eigenWavevector";

export const BLOCH_PATHS = {
  GXMYG: "Γ – X – M – Y – Γ",
  GX: "Γ – X",
  GY: "Γ – Y",
  GXMG: "Γ – X – M – Γ",
  G: "Γ only",
} as const satisfies Record<FdmBlochRequest["route"], string>;

export function suggestedBlochPath(source: AnalysisSource | null): string {
  const path = source?.kind === "standalone-file" ? source.path
    : source?.kind === "saved-run" ? source.folderPath : null;
  return path && /\.zarr\/?$/i.test(path) ? path.replace(/\/$/, "") : "";
}

export function validateBlochRequest(request: FdmBlochRequest) {
  const { count, intervals, route, path } = request;
  const samples = 1 + (route.length - 1) * intervals;
  const error =
    !path.startsWith("/") || !/\.zarr\/?$/i.test(path)
      ? "Enter the absolute path to the Fullmag .zarr root on the server."
      : !Number.isInteger(intervals) || intervals < 1 || intervals > 16
        ? "Use 1–16 intervals per segment."
        : !Number.isInteger(count) || count < 1 || count > 32
          ? "Choose 1–32 modes per point."
          : samples * count > 256
            ? "At most 256 modes can be saved. Reduce the intervals or mode count."
            : null;
  return { error, samples, vectors: samples * count };
}

function triple(input: readonly number[]): [number, number, number] {
  if (input.length !== 3 || !input.every(Number.isFinite)) {
    throw new Error("Expected three finite coordinates in the Bloch result.");
  }
  return [input[0], input[1], input[2]];
}

/** Preserve traversal, including both visits to Γ. The producer owns branch assignment. */
export function blochBandData(jobId: string, result: FdmBlochResult): NativeBlochDispersionPayload {
  const dims = triple(result.grid);
  const cell = triple(result.cell_m);
  const direction = triple(result.m0_dir);
  if (!dims.every((v) => Number.isSafeInteger(v) && v > 0) || dims[0] * dims[1] * dims[2] > 65536 ||
      cell.some((v) => v <= 0) || Math.hypot(...direction) === 0 ||
      !result.source_hash || !Number.isFinite(result.max_residual) || result.max_residual < 0 ||
      !result.samples.length || result.samples.length > 65) {
    throw new Error("Invalid Bloch grid, provenance or sample count.");
  }
  const vectors = result.samples.map((sample) => triple(sample.k_vector_rad_per_m));
  const path = computeBlochPathCoordinatesRadPerUm(vectors, { preserveTraversal: true });
  const samples = result.samples.map((sample, index) => ({
    sampleIndex: sample.sample_index,
    sampleId: sample.sample_id,
    label: sample.label,
    kVectorRadPerM: vectors[index],
    kCoordRadPerUm: path.coordsRadPerUm[index],
  }));
  const sampleIds = new Set<string>();
  const branches = new Set<string>();
  const modes: BlochDispersionModePoint[] = [];
  let fMinGHz = Infinity;
  let fMaxGHz = -Infinity;
  result.samples.forEach((sample, index) => {
    const { sampleId, sampleIndex, label, kVectorRadPerM, kCoordRadPerUm } = samples[index];
    if (sampleIndex !== index || !sampleId || sampleIds.has(sampleId) ||
        !sample.modes.length || sample.modes.length > 32 || modes.length + sample.modes.length > 256) {
      throw new Error("Incomplete or ambiguous Bloch sample.");
    }
    sampleIds.add(sampleId);
    const localBranches = new Set<string>();
    sample.modes.forEach((mode, modeIndex) => {
      if (mode.mode_index !== modeIndex || !mode.branch_id || localBranches.has(mode.branch_id) ||
          !mode.quantity_id || !Number.isFinite(mode.frequency_hz) || mode.frequency_hz <= 0 ||
          !Number.isFinite(mode.residual) || mode.residual < 0 || !Number.isFinite(mode.overlap)) {
        throw new Error("Invalid Bloch mode identity, frequency or diagnostics.");
      }
      localBranches.add(mode.branch_id);
      branches.add(mode.branch_id);
      const frequencyGHz = mode.frequency_hz * 1e-9;
      fMinGHz = Math.min(fMinGHz, frequencyGHz);
      fMaxGHz = Math.max(fMaxGHz, frequencyGHz);
      modes.push({
        id: `fdm-bloch:${jobId}:${sampleIndex}:${modeIndex}`,
        sampleIndex, sampleId, sampleLabel: label, kVectorRadPerM, kCoordRadPerUm, modeIndex,
        branchId: samples.length > 1 ? mode.branch_id : undefined,
        label: `Mode ${modeIndex + 1}`,
        frequencyGHz,
        quantityId: mode.quantity_id,
        hasSpatialVector: true,
        discretization: "fdm",
      });
    });
  });
  return {
    samples, modes, fMinGHz, fMaxGHz,
    axisLabel: samples.length === 1 ? "Mode number at Γ" : path.axisLabel,
    kMinRadPerUm: Math.min(...path.coordsRadPerUm),
    kMaxRadPerUm: Math.max(...path.coordsRadPerUm),
    isCollinear: path.isCollinear,
    branchCount: branches.size,
    branchTracking: samples.length === 1 ? "untracked" : "tracked",
  };
}

/** FMVP v2 uses x-fastest full-grid cells with three interleaved complex values each. */
export function blochSpatialData(
  result: FdmBlochResult, mode: BlochDispersionModePoint, field: DecodedFieldVector,
) {
  const [nx, ny, nz] = triple(result.grid);
  const n = nx * ny * nz;
  if (field.formatVersion !== 2 || field.dtype !== "float64" || field.nComp !== 6 ||
      field.pointCount !== n || field.values.length !== 6 * n ||
      field.grid.some((v, i) => v !== result.grid[i]) || field.quantityId !== mode.quantityId ||
      !field.values.every(Number.isFinite)) {
    throw new Error("The returned mode does not match the selected Bloch field or grid.");
  }
  const components = Array.from({ length: 6 }, () => new Float64Array(n));
  // A full vector node has undefined phase, just like a zero-filled cell outside the film.
  // Keep even the smallest nonzero component. This mask describes only this mode.
  const supportMask = new Uint8Array(n);
  for (let i = 0; i < n; i++) {
    for (let c = 0; c < components.length; c++) {
      const value = field.values[6 * i + c];
      components[c][i] = value;
      if (value !== 0) supportMask[i] = 1;
    }
  }
  const [reX, imX, reY, imY, reZ, imZ] = components;
  const [dx, dy, dz] = triple(result.cell_m);
  return {
    kind: "fdm-grid" as const, nx, ny, nz, supportMask,
    blochKRadPerM: mode.kVectorRadPerM,
    vector: { reX, imX, reY, imY, reZ, imZ },
    // The solver references the physical Bloch phase to the centre of one cell period.
    bounds: [-nx * dx / 2, nx * dx / 2, -ny * dy / 2, ny * dy / 2, -nz * dz / 2, nz * dz / 2] as const,
    frequencyHz: mode.frequencyGHz * 1e9,
    label: mode.label,
    m0Dir: triple(result.m0_dir),
  };
}

export function blochFieldRef(
  mode: BlochDispersionModePoint, sourceId: string, payloadLeaseId: string,
  previous: ActiveResultFieldRef | null,
): ActiveResultFieldRef {
  return {
    id: mode.id, sourceId, sourceKind: "eigen-mode", discretization: "fdm",
    label: `${mode.sampleLabel || `k${mode.sampleIndex + 1}`} · ${mode.label}`,
    modeId: mode.id, sampleIndex: mode.sampleIndex, modeIndex: mode.modeIndex,
    frequencyHz: mode.frequencyGHz * 1e9,
    kVectorRadPerM: mode.kVectorRadPerM, kProvenance: "bloch",
    quantityId: mode.quantityId, payloadLeaseId, phasorConvention: "exp_plus_i_omega_t",
    component: previous?.component ?? "dominant",
    representation: previous?.representation ?? "amplitude",
    plane: previous?.plane ?? "xy", sliceFraction: previous?.sliceFraction ?? 0.5,
    showNodes: previous?.showNodes ?? true, showArrows: previous?.showArrows ?? false,
  };
}
