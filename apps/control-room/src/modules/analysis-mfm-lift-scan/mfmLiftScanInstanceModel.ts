import type {
  MfmLiftScanRequest,
  MfmLiftScanResource,
} from "@/kernel/api/apiTypes";

/**
 * Pure per-instance domain model for `MFM Lift-Scan` (`analysis.mfm-lift-scan`),
 * extracted out of monolithic `analysis-postprocess` (spec 36 §4, masterplan Stage 3).
 *
 * Guarantees:
 * - Separates live-session execution capability (`canComputeLiveScan` requires an active
 *   session with a supported magnetization state) from read-only saved-result viewing
 *   (`canOpenSavedScan` works cleanly without any active session!).
 * - Opening a saved scan NEVER triggers a simulation solve or live scan computation.
 */

export type MfmScanMode = "1d_profile" | "2d_map";

export type MfmDisplayQuantity =
  | "phase_deg"
  | "phase_rad"
  | "dFz_dz"
  | "d2Hz_dz2"
  | "dHz_dz"
  | "Hz_Apm";

export interface MfmLiftScanParams {
  readonly objectId: string;
  readonly liftNm: number;
  readonly tipMomentXAm2: number;
  readonly tipMomentYAm2: number;
  readonly tipMomentZAm2: number;
  readonly tipMonopoleAm: number;
  readonly cantileverQOverK: number;
  readonly scanMode: MfmScanMode;
  readonly nx: number;
  readonly ny: number;
  readonly pbcImagesX: number;
  readonly pbcImagesY: number;
  readonly selectedQuantity: MfmDisplayQuantity;
}

export const DEFAULT_MFM_LIFT_SCAN_PARAMS: Readonly<MfmLiftScanParams> = Object.freeze({
  objectId: "",
  liftNm: 40,
  tipMomentXAm2: 0,
  tipMomentYAm2: 0,
  tipMomentZAm2: 1e-16,
  tipMonopoleAm: 0,
  cantileverQOverK: 1e3,
  scanMode: "1d_profile",
  nx: 48,
  ny: 24,
  pbcImagesX: 0,
  pbcImagesY: 0,
  selectedQuantity: "phase_deg",
});

export interface MfmLiftScanCapabilityState {
  readonly canComputeLiveScan: boolean;
  readonly computeBlockedReason: string | null;
  readonly canOpenSavedScan: boolean;
  readonly savedArtifactId: string | null;
}

export function evaluateMfmLiftScanCapabilities(input: {
  readonly hasLiveSession: boolean;
  readonly hasSupportedMagnetizationState: boolean;
  readonly savedScanArtifactId?: string | null;
}): MfmLiftScanCapabilityState {
  const canComputeLiveScan = input.hasLiveSession && input.hasSupportedMagnetizationState;
  const computeBlockedReason = canComputeLiveScan
    ? null
    : !input.hasLiveSession
      ? "Computing a new MFM Lift-Scan requires an active live session; saved MFM scans remain readable offline."
      : "Active session does not currently expose a supported magnetization state for MFM stray-field lift scan.";
  return {
    canComputeLiveScan,
    computeBlockedReason,
    canOpenSavedScan: Boolean(input.savedScanArtifactId && input.savedScanArtifactId.trim().length > 0),
    savedArtifactId: input.savedScanArtifactId ?? null,
  };
}

export function validateMfmLiftScanParams(params: MfmLiftScanParams): string | null {
  if (!Number.isFinite(params.liftNm) || params.liftNm <= 0) {
    return "Dual-pass lift height must be strictly positive (> 0 nm).";
  }
  if (
    !Number.isFinite(params.tipMomentXAm2) ||
    !Number.isFinite(params.tipMomentYAm2) ||
    !Number.isFinite(params.tipMomentZAm2) ||
    !Number.isFinite(params.tipMonopoleAm)
  ) {
    return "Tip dipole moment and monopole charge must be finite SI values.";
  }
  if (!Number.isFinite(params.cantileverQOverK) || params.cantileverQOverK <= 0) {
    return "Cantilever Q_c / k_c must be strictly positive (> 0 m/N).";
  }
  if (!Number.isInteger(params.nx) || params.nx < 2 || params.nx > 128) {
    return "Horizontal sample count nx must be an integer between 2 and 128.";
  }
  if (params.scanMode === "2d_map" && (!Number.isInteger(params.ny) || params.ny < 2 || params.ny > 128)) {
    return "2D raster sample count ny must be an integer between 2 and 128.";
  }
  if (
    !Number.isInteger(params.pbcImagesX) ||
    params.pbcImagesX < 0 ||
    params.pbcImagesX > 16 ||
    !Number.isInteger(params.pbcImagesY) ||
    params.pbcImagesY < 0 ||
    params.pbcImagesY > 16
  ) {
    return "PBC image half-counts must be integers between 0 and 16.";
  }
  return null;
}

export function buildMfmLiftScanApiRequest(params: MfmLiftScanParams): MfmLiftScanRequest {
  const err = validateMfmLiftScanParams(params);
  if (err) throw new Error(err);
  return {
    ...(params.objectId.trim() ? { object_id: params.objectId.trim() } : {}),
    lift_m: Number((params.liftNm * 1e-9).toPrecision(12)),
    tip_moment_Am2: [params.tipMomentXAm2, params.tipMomentYAm2, params.tipMomentZAm2],
    tip_monopole_Am: params.tipMonopoleAm,
    cantilever_q_over_k: params.cantileverQOverK,
    nx: params.nx,
    ny: params.scanMode === "2d_map" ? params.ny : 1,
    pbc_images: [params.pbcImagesX, params.pbcImagesY],
  };
}

export interface OpenedMfmScanResult {
  readonly origin: "live-compute" | "saved-artifact";
  readonly artifactId: string | null;
  readonly resource: MfmLiftScanResource;
  readonly triggeredSimulationSolve: false;
}

/**
 * Opens an explicitly identified saved MFM scan artifact strictly read-only without
 * creating a session or triggering any simulation/compute call.
 */
export async function openSavedMfmScanArtifact(
  artifactId: string,
  reader: (id: string) => Promise<MfmLiftScanResource>,
): Promise<OpenedMfmScanResult> {
  const trimmed = artifactId.trim();
  if (!trimmed) {
    throw new Error("A saved MFM scan artifact identifier is required.");
  }
  const resource = await reader(trimmed);
  return {
    origin: "saved-artifact",
    artifactId: trimmed,
    resource,
    triggeredSimulationSolve: false,
  };
}

/**
 * Executes a live MFM Lift-Scan ONLY when session capabilities confirm a supported
 * magnetization state (fail-closed otherwise).
 */
export async function executeLiveMfmLiftScan(
  params: MfmLiftScanParams,
  capabilities: MfmLiftScanCapabilityState,
  runner: (request: MfmLiftScanRequest, signal?: AbortSignal) => Promise<MfmLiftScanResource>,
  signal?: AbortSignal,
): Promise<OpenedMfmScanResult> {
  if (!capabilities.canComputeLiveScan) {
    throw new Error(
      capabilities.computeBlockedReason ?? "MFM Lift-Scan computation is unavailable in this mode.",
    );
  }
  const request = buildMfmLiftScanApiRequest(params);
  const resource = await runner(request, signal);
  return {
    origin: "live-compute",
    artifactId: null,
    resource,
    triggeredSimulationSolve: false,
  };
}
