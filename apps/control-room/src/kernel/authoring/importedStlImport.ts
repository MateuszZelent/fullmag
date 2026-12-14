import { STL_UPLOAD_MAX_BYTES } from "../api/transportLimits";
import type {
  ImportSessionAssetRequest,
  JsonObject,
  RequestOptions,
  SessionAssetImportFromSessionRequest,
  SessionAssetImportFromSessionResponse,
  SessionAssetImportResponse,
  WorkspaceLimitsPatch,
  WorkspaceLimitsResource,
} from "../api/apiTypes";
import {
  submitWithImportLimitConsent,
  type ScriptImportLimitConfirmation,
} from "../persistence/ImportLimitConsent";
import { bytesToBase64 } from "../persistence/ProjectDocumentController";

export const STL_IMPORT_MAX_BYTES = STL_UPLOAD_MAX_BYTES;

export const STL_LENGTH_UNITS = ["m", "mm", "um", "nm"] as const;
export type StlLengthUnit = (typeof STL_LENGTH_UNITS)[number];

export interface StlFileInput {
  readonly name: string;
  readonly size: number;
  arrayBuffer(): Promise<ArrayBuffer>;
}

export interface ImportedStlSourceApi {
  readonly persistence: {
    readonly assets: {
      import(
        request: ImportSessionAssetRequest,
        options?: RequestOptions,
      ): Promise<SessionAssetImportResponse>;
      importFromSession?: (
        request: SessionAssetImportFromSessionRequest,
        options?: RequestOptions,
      ) => Promise<SessionAssetImportFromSessionResponse>;
    };
  };
}

export interface ImportedStlGeometry {
  readonly geometry: JsonObject;
  readonly name: string;
}

const UNIT_TO_METRES: Record<StlLengthUnit, number> = {
  m: 1,
  mm: 1e-3,
  um: 1e-6,
  nm: 1e-9,
};

export function stlScaleToSi(scale: number, units: StlLengthUnit): number | null {
  const effective = scale * UNIT_TO_METRES[units];
  return Number.isFinite(effective) && effective > 0 ? effective : null;
}

function record(value: unknown): Record<string, unknown> | null {
  return value !== null && typeof value === "object" && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : null;
}

function nonempty(value: unknown): string | null {
  return typeof value === "string" && value.trim().length > 0 ? value : null;
}

export function validateStlImport(
  fileName: string,
  fileSize: number,
  units: unknown,
  scale: unknown,
): string | null {
  if (!fileName.toLowerCase().endsWith(".stl")) {
    return "Choose an STL file ending in .stl.";
  }
  if (!Number.isSafeInteger(fileSize) || fileSize <= 0) {
    return "The STL file is empty or its size is invalid.";
  }
  if (fileSize > STL_IMPORT_MAX_BYTES) {
    return "STL files must be smaller than 96 MiB for the upload transport.";
  }
  if (!STL_LENGTH_UNITS.includes(units as StlLengthUnit)) {
    return "Choose the length unit used by the STL coordinates.";
  }
  if (typeof scale !== "number" || !Number.isFinite(scale) || scale <= 0) {
    return "Scale must be a finite number greater than zero.";
  }
  if (stlScaleToSi(scale, units as StlLengthUnit) === null) {
    return "The selected unit and scale must produce a finite, positive value in metres.";
  }
  return null;
}

interface StlImportLimitReview {
  readonly confirm: ScriptImportLimitConfirmation;
  readonly updateLimits: (patch: WorkspaceLimitsPatch) => Promise<WorkspaceLimitsResource>;
  readonly assertCurrent: () => void;
}

export async function importStlSourceGeometry(
  api: ImportedStlSourceApi,
  file: StlFileInput,
  units: StlLengthUnit,
  scale: number,
  options?: RequestOptions,
  review?: StlImportLimitReview,
): Promise<ImportedStlGeometry> {
  const invalid = validateStlImport(file.name, file.size, units, scale);
  if (invalid) throw new Error(invalid);

  const bytes = new Uint8Array(await file.arrayBuffer());
  if (bytes.byteLength !== file.size || bytes.byteLength === 0) {
    throw new Error("The selected STL file could not be read completely.");
  }

  const request: ImportSessionAssetRequest = {
    content_base64: bytesToBase64(bytes),
    file_name: file.name,
    target_realization: "geometry",
  };
  const response = record(await submitWithImportLimitConsent({
    request,
    submit: (payload) => api.persistence.assets.import(payload, options),
    withConsent: (payload, limitConsent) => ({ ...payload, limit_consent: limitConsent }),
    scopeLabel: "STL surface import",
    ...review,
  }));
  const assetId = nonempty(response?.asset_id);
  const storedPath = nonempty(response?.stored_path);
  const digest = nonempty(response?.content_sha256)?.toLowerCase() ?? null;
  if (!assetId || !storedPath || !digest || !/^[a-f0-9]{64}$/.test(digest)) {
    throw new Error("The asset service did not return a content-addressed STL source.");
  }

  const displayName = file.name.replace(/\.stl$/i, "").trim() || "Imported STL";
  return {
    geometry: {
      geometry_kind: "ImportedGeometry",
      geometry_params: {
        format: "stl",
        scale: stlScaleToSi(scale, units)!,
        source: storedPath,
      },
      source_asset: {
        archive_path: "project/assets/" + digest + ".stl",
        asset_id: assetId,
        content_sha256: digest,
      },
    },
    name: displayName,
  };
}

/**
 * Derive a session-relative path when `candidatePath` is already relative or
 * sits inside `sessionDir`. Returns `null` if `candidatePath` is outside the
 * active session directory.
 */
export function resolveStlSessionRelativePath(
  candidatePath: string,
  sessionDir: string | null | undefined,
): string | null {
  const trimmed = candidatePath.trim();
  if (!trimmed) return null;
  const normalized = trimmed.replace(/\\/g, "/");
  const isAbsolute =
    normalized.startsWith("/") || /^[a-zA-Z]:\//.test(normalized);
  if (!isAbsolute) {
    return normalized.replace(/^\.\/+/, "");
  }
  if (!sessionDir || sessionDir.trim().length === 0) {
    return null;
  }
  const normalizedSessionDir = sessionDir
    .trim()
    .replace(/\\/g, "/")
    .replace(/\/+$/, "");
  if (
    normalizedSessionDir.length > 0 &&
    normalized.startsWith(normalizedSessionDir + "/")
  ) {
    const relative = normalized.slice(normalizedSessionDir.length + 1);
    return relative.length > 0 ? relative : null;
  }
  return null;
}

export function validateStlPathImport(
  pathOrName: string,
  units: unknown,
  scale: unknown,
): string | null {
  const trimmed = pathOrName.trim();
  if (!trimmed || !trimmed.toLowerCase().endsWith(".stl")) {
    return "Choose an STL file ending in .stl.";
  }
  if (!STL_LENGTH_UNITS.includes(units as StlLengthUnit)) {
    return "Choose the length unit used by the STL coordinates.";
  }
  if (typeof scale !== "number" || !Number.isFinite(scale) || scale <= 0) {
    return "Scale must be a finite number greater than zero.";
  }
  if (stlScaleToSi(scale, units as StlLengthUnit) === null) {
    return "The selected unit and scale must produce a finite, positive value in metres.";
  }
  return null;
}

export async function importStlFromSessionAsset(
  api: ImportedStlSourceApi,
  relativePath: string,
  units: StlLengthUnit,
  scale: number,
  options?: RequestOptions,
  review?: StlImportLimitReview,
): Promise<ImportedStlGeometry> {
  const invalid = validateStlPathImport(relativePath, units, scale);
  if (invalid) throw new Error(invalid);
  const importFromSession = api.persistence.assets.importFromSession;
  if (!importFromSession) {
    throw new Error("Session asset import endpoint is unavailable.");
  }

  const request: SessionAssetImportFromSessionRequest = {
    relative_path: relativePath.trim(),
    target_realization: "geometry",
  };
  const response = record(await submitWithImportLimitConsent({
    request,
    submit: (payload) => importFromSession(payload, options),
    withConsent: (payload, limitConsent) => ({ ...payload, limit_consent: limitConsent }),
    scopeLabel: "STL surface import",
    ...review,
  }));

  const storedPath = nonempty(response?.absolute_path);
  const digest = nonempty(response?.sha256)?.toLowerCase() ?? null;
  const responseName =
    nonempty(response?.name) ??
    relativePath.trim().split(/[\\/]/).at(-1) ??
    "Imported STL";
  if (!storedPath || !digest || !/^[a-f0-9]{64}$/.test(digest)) {
    throw new Error("The session asset service did not return a validated STL source.");
  }

  const displayName = responseName.replace(/\.stl$/i, "").trim() || "Imported STL";
  const assetId = `stl-${digest.slice(0, 16)}`;
  return {
    geometry: {
      geometry_kind: "ImportedGeometry",
      geometry_params: {
        format: "stl",
        scale: stlScaleToSi(scale, units)!,
        source: storedPath,
      },
      source_asset: {
        archive_path: "project/assets/" + digest + ".stl",
        asset_id: assetId,
        content_sha256: digest,
      },
    },
    name: displayName,
  };
}
