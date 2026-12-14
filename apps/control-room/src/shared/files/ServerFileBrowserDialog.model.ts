import type {
  ServerFsEntryKind,
  ServerFsEntryResource,
  ServerFsRootResource,
} from "@/kernel/api/apiTypes";
import type { ServerFileBrowserMode } from "@/kernel/runtime/serverFileBrowserBridge";

export type ServerFileBrowserDialogMode =
  | ServerFileBrowserMode
  | "browse"
  | "open-project"
  | "save-project"
  | "pick-directory"
  | "pick-file";

export type NormalizedBrowserIntent =
  | "open-file"
  | "save-file"
  | "select-dir"
  | "browse";

export interface NormalizedBrowserModeConfig {
  readonly intent: NormalizedBrowserIntent;
  readonly preferSessionRoot: boolean;
  readonly defaultTitle: string;
  readonly defaultConfirmLabel: string;
  readonly defaultExtensions: readonly string[];
  readonly defaultExtension: string | null;
}

export interface ServerBreadcrumbSegment {
  readonly isCurrent: boolean;
  readonly isRoot: boolean;
  readonly label: string;
  readonly path: string;
}

export type ServerEntrySortKey = "name" | "kind" | "size" | "modified";
export type SortDirection = "asc" | "desc";

export interface RecentServerLocation {
  readonly label: string;
  readonly path: string;
  readonly visitedAt: number;
}

const COMPOUND_EXTENSIONS = [
  ".zarr.zip",
  ".field-state.json",
  ".mesh.json",
  ".canonical.py",
  ".tar.gz",
] as const;

const WINDOWS_RESERVED_NAMES = new Set([
  "con",
  "prn",
  "aux",
  "nul",
  "com1",
  "com2",
  "com3",
  "com4",
  "com5",
  "com6",
  "com7",
  "com8",
  "com9",
  "lpt1",
  "lpt2",
  "lpt3",
  "lpt4",
  "lpt5",
  "lpt6",
  "lpt7",
  "lpt8",
  "lpt9",
]);

const RECENT_LOCATIONS_STORAGE_PREFIX = "fullmag.server_browser.recent_locations.v1::";
const MAX_RECENT_LOCATIONS = 8;

export function normalizeBrowserMode(
  mode: ServerFileBrowserDialogMode,
): NormalizedBrowserModeConfig {
  switch (mode) {
    case "open-project":
      return {
        defaultConfirmLabel: "Open Project",
        defaultExtension: ".fms",
        defaultExtensions: [".fms"],
        defaultTitle: "Open Project",
        intent: "open-file",
        preferSessionRoot: false,
      };
    case "save-project":
      return {
        defaultConfirmLabel: "Save Project",
        defaultExtension: ".fms",
        defaultExtensions: [".fms"],
        defaultTitle: "Save Project As",
        intent: "save-file",
        preferSessionRoot: false,
      };
    case "pick-directory":
    case "select-dir":
      return {
        defaultConfirmLabel: "Select Folder",
        defaultExtension: null,
        defaultExtensions: [],
        defaultTitle: "Select Server Folder",
        intent: "select-dir",
        preferSessionRoot: false,
      };
    case "pick-file":
    case "open-file":
      return {
        defaultConfirmLabel: "Open",
        defaultExtension: null,
        defaultExtensions: [],
        defaultTitle: "Open Server File",
        intent: "open-file",
        preferSessionRoot: false,
      };
    case "save-file":
      return {
        defaultConfirmLabel: "Save",
        defaultExtension: null,
        defaultExtensions: [],
        defaultTitle: "Save on Server",
        intent: "save-file",
        preferSessionRoot: false,
      };
    case "browse-session":
      return {
        defaultConfirmLabel: "Done",
        defaultExtension: null,
        defaultExtensions: [],
        defaultTitle: "Session Files",
        intent: "browse",
        preferSessionRoot: true,
      };
    case "browse":
      return {
        defaultConfirmLabel: "Done",
        defaultExtension: null,
        defaultExtensions: [],
        defaultTitle: "Server File Browser",
        intent: "browse",
        preferSessionRoot: false,
      };
  }
}

export function isNavigableDirectoryEntry(
  entry: Pick<ServerFsEntryResource, "kind">,
  allowBundleDirs = false,
): boolean {
  if (entry.kind === "dir") return true;
  if (entry.kind === "run_dir" || entry.kind === "zarr") {
    return !allowBundleDirs;
  }
  return false;
}

export function isBundleDirectoryKind(kind: ServerFsEntryKind): boolean {
  return kind === "run_dir" || kind === "zarr";
}

export function entryKindLabel(kind: ServerFsEntryKind): string {
  switch (kind) {
    case "dir":
      return "Folder";
    case "run_dir":
      return "Simulation";
    case "zarr":
      return "Zarr";
    case "project":
      return "Project";
    case "script":
      return "Script";
    case "mesh":
      return "Mesh";
    case "field_state":
      return "Field";
    case "hdf5":
      return "HDF5";
    case "csv":
      return "CSV";
    case "file":
      return "File";
  }
}

/**
 * Splits a filename into stem + extension so CSS truncation can hide the middle
 * of long stems while keeping the file extension visible.
 */
export function splitFileNameForDisplay(name: string): {
  readonly extension: string;
  readonly stem: string;
} {
  const lower = name.toLowerCase();
  for (const compound of COMPOUND_EXTENSIONS) {
    if (lower.endsWith(compound) && name.length > compound.length) {
      return {
        extension: name.slice(name.length - compound.length),
        stem: name.slice(0, name.length - compound.length),
      };
    }
  }
  const dotIndex = name.lastIndexOf(".");
  if (dotIndex > 0 && dotIndex < name.length - 1) {
    return {
      extension: name.slice(dotIndex),
      stem: name.slice(0, dotIndex),
    };
  }
  return { extension: "", stem: name };
}

export function normalizeComparablePath(path: string): string {
  const unified = path.replace(/\\/g, "/");
  if (unified === "/") return "/";
  return unified.replace(/\/+$/, "");
}

export function joinServerPath(
  dirPath: string,
  childName: string,
  separator: "/" | "\\" = "/",
): string {
  const effectiveSep =
    dirPath.includes("\\") && !dirPath.includes("/") ? "\\" : separator;
  const trimmedDir =
    dirPath === "/" || /^[a-zA-Z]:[\\/]?$/.test(dirPath)
      ? dirPath.replace(/[\\/]+$/, "") + effectiveSep
      : dirPath.replace(/[\\/]+$/, "");
  const cleanChild = childName.replace(/^[\\/]+/, "");
  if (trimmedDir.endsWith("/") || trimmedDir.endsWith("\\")) {
    return `${trimmedDir}${cleanChild}`;
  }
  return `${trimmedDir}${effectiveSep}${cleanChild}`;
}

/**
 * Builds clickable breadcrumb segments strictly anchored at the active jail
 * root so users can never generate or click a path above the authorized root.
 */
export function buildRootAnchoredBreadcrumbs(
  currentPath: string,
  roots: readonly ServerFsRootResource[],
  rootId: string | null,
  separator: "/" | "\\" = "/",
): readonly ServerBreadcrumbSegment[] {
  const trimmedCurrent = currentPath.trim();
  if (!trimmedCurrent) return [];

  const matchedRoot = findAnchorRoot(trimmedCurrent, roots, rootId);
  if (!matchedRoot) {
    const label = baseNameOfPath(trimmedCurrent) || trimmedCurrent;
    return [
      {
        isCurrent: true,
        isRoot: true,
        label,
        path: trimmedCurrent,
      },
    ];
  }

  const rootNorm = normalizeComparablePath(matchedRoot.path);
  const currentNorm = normalizeComparablePath(trimmedCurrent);
  const isWindowsRoot = matchedRoot.path.includes("\\") && !matchedRoot.path.includes("/");
  const effectiveSep: "/" | "\\" = isWindowsRoot ? "\\" : separator;

  const comparableRoot = isWindowsRoot ? rootNorm.toLowerCase() : rootNorm;
  const comparableCurrent = isWindowsRoot ? currentNorm.toLowerCase() : currentNorm;

  if (comparableCurrent === comparableRoot) {
    return [
      {
        isCurrent: true,
        isRoot: true,
        label: matchedRoot.label,
        path: matchedRoot.path,
      },
    ];
  }

  const prefix = comparableRoot === "/" ? "/" : `${comparableRoot}/`;
  if (!comparableCurrent.startsWith(prefix)) {
    return [
      {
        isCurrent: true,
        isRoot: true,
        label: baseNameOfPath(trimmedCurrent) || trimmedCurrent,
        path: trimmedCurrent,
      },
    ];
  }

  const remainder = currentNorm.slice(prefix.length);
  const parts = remainder.split("/").filter((part) => part.length > 0);
  const segments: ServerBreadcrumbSegment[] = [
    {
      isCurrent: parts.length === 0,
      isRoot: true,
      label: matchedRoot.label,
      path: matchedRoot.path,
    },
  ];

  let runningPath = matchedRoot.path;
  parts.forEach((part, index) => {
    runningPath = joinServerPath(runningPath, part, effectiveSep);
    segments.push({
      isCurrent: index === parts.length - 1,
      isRoot: false,
      label: part,
      path: runningPath,
    });
  });

  return segments;
}

function findAnchorRoot(
  currentPath: string,
  roots: readonly ServerFsRootResource[],
  rootId: string | null,
): ServerFsRootResource | null {
  if (rootId) {
    const byId = roots.find((root) => root.id === rootId);
    if (byId && pathIsWithinRoot(currentPath, byId.path)) {
      return byId;
    }
  }
  let best: ServerFsRootResource | null = null;
  let bestLength = -1;
  for (const root of roots) {
    if (!pathIsWithinRoot(currentPath, root.path)) continue;
    const len = normalizeComparablePath(root.path).length;
    if (len > bestLength) {
      best = root;
      bestLength = len;
    }
  }
  return best;
}

export function pathIsWithinRoot(candidatePath: string, rootPath: string): boolean {
  const isWin = rootPath.includes("\\") && !rootPath.includes("/");
  const normCandidate = normalizeComparablePath(candidatePath);
  const normRoot = normalizeComparablePath(rootPath);
  const a = isWin ? normCandidate.toLowerCase() : normCandidate;
  const b = isWin ? normRoot.toLowerCase() : normRoot;
  if (a === b) return true;
  if (b === "/") return a.startsWith("/");
  return a.startsWith(`${b}/`);
}

export function baseNameOfPath(path: string): string {
  const cleaned = path.replace(/[\\/]+$/, "");
  if (!cleaned) return path;
  const idx = Math.max(cleaned.lastIndexOf("/"), cleaned.lastIndexOf("\\"));
  return idx >= 0 ? cleaned.slice(idx + 1) : cleaned;
}

/**
 * Validates a single-segment filename or folder name entered by the user.
 * Returns an error string when invalid, or `null` when valid.
 */
export function validateSingleSegmentName(rawName: string): string | null {
  const trimmed = rawName.trim();
  if (!trimmed) return "Enter a name.";
  if (trimmed === "." || trimmed === "..") {
    return "Name cannot be '.' or '..'.";
  }
  if (/[\\/]/.test(trimmed)) {
    return "Name cannot contain path separators ('/' or '\\').";
  }
  if (/[\u0000-\u001f\u007f]/.test(trimmed)) {
    return "Name contains invalid control characters.";
  }
  if (trimmed.includes("..")) {
    return "Name cannot contain '..'.";
  }
  if (trimmed.length > 240) {
    return "Name is too long (maximum 240 characters).";
  }
  const stem = trimmed.split(".")[0]?.toLowerCase() ?? "";
  if (WINDOWS_RESERVED_NAMES.has(stem)) {
    return `"${trimmed}" is a reserved operating-system filename.`;
  }
  return null;
}

export function resolveSaveFileName(
  rawName: string,
  defaultExtension: string | null | undefined,
): { readonly error: string | null; readonly fileName: string } {
  const trimmed = rawName.trim();
  const baseError = validateSingleSegmentName(trimmed);
  if (baseError) {
    return { error: baseError, fileName: trimmed };
  }
  const normalizedExt = defaultExtension?.trim();
  if (!normalizedExt) {
    return { error: null, fileName: trimmed };
  }
  const dottedExt = normalizedExt.startsWith(".")
    ? normalizedExt
    : `.${normalizedExt}`;
  if (trimmed.toLowerCase().endsWith(dottedExt.toLowerCase())) {
    return { error: null, fileName: trimmed };
  }
  return { error: null, fileName: `${trimmed}${dottedExt}` };
}

export function matchesAcceptedExtensions(
  entryName: string,
  extensions: readonly string[] | undefined,
): boolean {
  if (!extensions || extensions.length === 0) return true;
  const lower = entryName.toLowerCase();
  return extensions.some((ext) => {
    const clean = ext.trim().toLowerCase();
    if (!clean) return false;
    const dotted = clean.startsWith(".") ? clean : `.${clean}`;
    return lower.endsWith(dotted);
  });
}

export function filterAndSortEntries(
  entries: readonly ServerFsEntryResource[],
  options: {
    readonly allowBundleDirs?: boolean;
    readonly filterText?: string;
    readonly intent: NormalizedBrowserIntent;
    readonly sortDirection: SortDirection;
    readonly sortKey: ServerEntrySortKey;
  },
): readonly ServerFsEntryResource[] {
  const query = options.filterText?.trim().toLowerCase() ?? "";
  const filtered = entries.filter((entry) => {
    if (options.intent === "select-dir") {
      const isDir = entry.kind === "dir" || isBundleDirectoryKind(entry.kind);
      if (!isDir) return false;
    }
    if (query.length > 0 && !entry.name.toLowerCase().includes(query)) {
      return false;
    }
    return true;
  });

  const dirMultiplier = options.sortDirection === "asc" ? 1 : -1;
  return [...filtered].sort((a, b) => {
    const aDir = isNavigableDirectoryEntry(a, options.allowBundleDirs) ? 0 : 1;
    const bDir = isNavigableDirectoryEntry(b, options.allowBundleDirs) ? 0 : 1;
    if (aDir !== bDir) return aDir - bDir;

    let cmp = 0;
    switch (options.sortKey) {
      case "name":
        cmp = a.name.localeCompare(b.name, undefined, {
          numeric: true,
          sensitivity: "base",
        });
        break;
      case "kind":
        cmp = entryKindLabel(a.kind).localeCompare(entryKindLabel(b.kind));
        break;
      case "size":
        cmp = (a.size_bytes ?? -1) - (b.size_bytes ?? -1);
        break;
      case "modified":
        cmp = (a.modified_unix_ms ?? 0) - (b.modified_unix_ms ?? 0);
        break;
    }
    if (cmp !== 0) return cmp * dirMultiplier;
    return a.name.localeCompare(b.name, undefined, {
      numeric: true,
      sensitivity: "base",
    });
  });
}

export function formatByteSize(bytes: number | null | undefined): string {
  if (bytes === null || bytes === undefined || !Number.isFinite(bytes) || bytes < 0) {
    return "—";
  }
  if (bytes < 1024) return `${Math.round(bytes)} B`;
  const units = ["KiB", "MiB", "GiB", "TiB"] as const;
  let value = bytes / 1024;
  let unitIndex = 0;
  while (value >= 1024 && unitIndex < units.length - 1) {
    value /= 1024;
    unitIndex += 1;
  }
  const precision = value >= 100 ? 0 : value >= 10 ? 1 : 2;
  return `${value.toFixed(precision)} ${units[unitIndex]}`;
}

export function formatModifiedTime(unixMs: number | null | undefined): string {
  if (unixMs === null || unixMs === undefined || !Number.isFinite(unixMs) || unixMs <= 0) {
    return "—";
  }
  try {
    const date = new Date(unixMs);
    const year = date.getFullYear();
    const month = String(date.getMonth() + 1).padStart(2, "0");
    const day = String(date.getDate()).padStart(2, "0");
    const hours = String(date.getHours()).padStart(2, "0");
    const minutes = String(date.getMinutes()).padStart(2, "0");
    return `${year}-${month}-${day} ${hours}:${minutes}`;
  } catch {
    return "—";
  }
}

export function recentLocationsStorageKey(apiBaseUrl: string): string {
  return `${RECENT_LOCATIONS_STORAGE_PREFIX}${apiBaseUrl.trim().replace(/\/+$/, "")}`;
}

export function loadRecentServerLocations(
  apiBaseUrl: string,
  storage?: Pick<Storage, "getItem"> | null,
): readonly RecentServerLocation[] {
  const store = storage ?? safeLocalStorage();
  if (!store || !apiBaseUrl) return [];
  try {
    const raw = store.getItem(recentLocationsStorageKey(apiBaseUrl));
    if (!raw) return [];
    const parsed: unknown = JSON.parse(raw);
    if (!Array.isArray(parsed)) return [];
    return parsed
      .filter(
        (item): item is RecentServerLocation =>
          Boolean(item) &&
          typeof item === "object" &&
          typeof (item as Record<string, unknown>).path === "string" &&
          typeof (item as Record<string, unknown>).label === "string" &&
          typeof (item as Record<string, unknown>).visitedAt === "number",
      )
      .slice(0, MAX_RECENT_LOCATIONS);
  } catch {
    return [];
  }
}

export function recordRecentServerLocation(
  apiBaseUrl: string,
  path: string,
  label?: string,
  storage?: Pick<Storage, "getItem" | "setItem"> | null,
): readonly RecentServerLocation[] {
  const trimmedPath = path.trim();
  if (!apiBaseUrl || !trimmedPath) return [];
  const store = storage ?? safeLocalStorage();
  const existing = loadRecentServerLocations(apiBaseUrl, store);
  const norm = normalizeComparablePath(trimmedPath);
  const entry: RecentServerLocation = {
    label: label?.trim() || baseNameOfPath(trimmedPath) || trimmedPath,
    path: trimmedPath,
    visitedAt: Date.now(),
  };
  const next = [
    entry,
    ...existing.filter((item) => normalizeComparablePath(item.path) !== norm),
  ].slice(0, MAX_RECENT_LOCATIONS);

  if (store) {
    try {
      store.setItem(recentLocationsStorageKey(apiBaseUrl), JSON.stringify(next));
    } catch {
      // Ignore quota / privacy errors.
    }
  }
  return next;
}

function safeLocalStorage(): Storage | null {
  if (typeof window === "undefined") return null;
  try {
    return window.localStorage;
  } catch {
    return null;
  }
}
