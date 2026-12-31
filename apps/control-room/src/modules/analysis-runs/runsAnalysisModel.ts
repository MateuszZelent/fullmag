import type {
  AnalysisDatasetDescriptor,
  AnalysisDatasetKind,
  AnalysisSource,
  AnalysisSourceCapabilities,
  AnalyzeModuleId,
  DerivedDataset,
  FolderBatchAnalysisSource,
  FolderSweepParameterSpec,
  OpenAnalyzeForSourceInput,
  SavedRunAnalysisSource,
  StandaloneFileAnalysisSource,
  StorageLike,
} from "@/kernel/analysis";
import {
  compatibleModulesForDatasetKind,
  resolveFolderPathForSource,
} from "@/kernel/analysis";
import type {
  FolderScanMember,
  TrajectoryFileSummary,
  TrajectoryFolderScanResponse,
  TrajectoryFormat,
  TrajectoryPostprocessingClient,
  TrajectoryPostprocessingClientOptions,
  WorkspaceBrowseEntry,
} from "@/shared/domain/analysis/trajectoryPostprocessingApi";
import { scanTrajectoryFolder } from "@/shared/domain/analysis/trajectoryPostprocessingApi";

export type RunsFilterCategory = "all" | "fem" | "fdm" | "sweeps" | "zarr-h5";

export type RunDiscretizationLabel = "FEM" | "FDM" | "Mixed" | "Zarr/H5";

export type RunSourceBadge =
  | "Active Study"
  | "Saved Run"
  | "Project Run"
  | "Folder Sweep"
  | "Trajectory";

export interface RunShelfEntry {
  readonly id: string;
  readonly source: AnalysisSource;
  readonly title: string;
  readonly subtitle: string;
  readonly category: Exclude<RunsFilterCategory, "all">;
  readonly sourceBadge: RunSourceBadge;
  readonly discretizationLabel: RunDiscretizationLabel;
  readonly statusLabel: string;
  readonly completedAt?: string;
  readonly folderPath?: string;
  readonly runId?: string;
  readonly projectId?: string;
  readonly sweepGroupKey?: string;
  readonly sweepParamName?: string;
  readonly sweepParamUnit?: string;
  readonly sweepParamValue?: number | string;
  readonly memberCount?: number;
  readonly provenance: Readonly<Record<string, string | number | boolean>>;
}

export interface SingleRunCard {
  readonly kind: "single";
  readonly entry: RunShelfEntry;
}

export interface SweepGroupCard {
  readonly kind: "sweep-group";
  readonly id: string;
  readonly label: string;
  readonly paramName: string;
  readonly paramUnit: string;
  readonly entries: readonly RunShelfEntry[];
  readonly folderBatchSource: FolderBatchAnalysisSource;
  readonly discretizationLabel: RunDiscretizationLabel;
  readonly category: Exclude<RunsFilterCategory, "all">;
}

export type RunsShelfItem = SingleRunCard | SweepGroupCard;

export interface RecentFolderEntry {
  readonly path: string;
  readonly label: string;
  readonly kind: "folder" | "trajectory" | "result";
  readonly lastUsedAt?: string;
  readonly workspaceItemId?: string;
}

export interface WorkspaceItemLike {
  readonly id: string;
  readonly kind: string;
  readonly name: string;
  readonly path: string;
  readonly status?: string;
  readonly project_id?: string | null;
  readonly modified_at?: string | null;
  readonly last_used_at?: string | null;
  readonly meta?: Readonly<Record<string, unknown>>;
}

export interface ProjectRunLike {
  readonly run_id: string;
  readonly catalog_state?: string | null;
  readonly completed_at?: string | null;
  readonly discretization?: string | null;
  readonly label?: string | null;
  readonly folder_path?: string | null;
  readonly sweep_group?: string | null;
  readonly sweep_param_name?: string | null;
  readonly sweep_param_unit?: string | null;
  readonly sweep_param_value?: number | string | null;
}

export interface CompareMatrixRow {
  readonly sourceId: string;
  readonly label: string;
  readonly role: "Active" | "Pinned";
  readonly sourceKindLabel: string;
  readonly discretizationLabel: RunDiscretizationLabel;
  readonly datasetCount: number;
  readonly derivedCount: number;
  readonly datasetKinds: readonly AnalysisDatasetKind[];
  readonly location: string;
  readonly source: AnalysisSource;
}

export interface HostPathValidationResult {
  readonly valid: boolean;
  readonly normalized: string;
  readonly error: string | null;
}

export interface RunsShelfFilterOptions {
  readonly search: string;
  readonly filter: RunsFilterCategory;
}

export interface DirectoryDialogSelectionInput {
  readonly mode: "folder" | "file" | "any";
  readonly targetPath: string;
  readonly entry?: WorkspaceBrowseEntry | null;
  readonly client?: TrajectoryPostprocessingClient;
  readonly clientOptions?: TrajectoryPostprocessingClientOptions;
  readonly scanFolder?: (folderPath: string) => Promise<TrajectoryFolderScanResponse>;
}

export const RECENT_FOLDERS_STORAGE_KEY = "fm:analysis-runs:recent-folders:v1";
export const MAX_RECENT_FOLDERS = 12;

export const RUNS_FILTER_PILLS: readonly {
  readonly id: RunsFilterCategory;
  readonly label: string;
}[] = [
  { id: "all", label: "All" },
  { id: "fem", label: "FEM" },
  { id: "fdm", label: "FDM" },
  { id: "sweeps", label: "Sweeps" },
  { id: "zarr-h5", label: "Zarr/H5" },
];

const UNICODE_MINUS = "\u2212";
const THIN_SPACE = "\u2009";

export function formatSignedValue(value: number | string, digits = 2): string {
  if (typeof value === "string") {
    return value.replace(/^-/, UNICODE_MINUS);
  }
  if (!Number.isFinite(value)) return "—";
  const rounded = Number.isInteger(value) ? String(value) : value.toFixed(digits);
  return rounded.startsWith("-") ? `${UNICODE_MINUS}${rounded.slice(1)}` : rounded;
}

export function formatParamReadout(
  name: string,
  value: number | string,
  unit?: string,
): string {
  const formattedVal = formatSignedValue(value);
  const unitSuffix = unit && unit.trim().length > 0 ? `${THIN_SPACE}${unit.trim()}` : "";
  return `${name} = ${formattedVal}${unitSuffix}`;
}

export function basenameFromPath(rawPath: string): string {
  const trimmed = rawPath.replace(/[\\/]+$/, "");
  if (!trimmed) return rawPath || "Root";
  const slashIndex = Math.max(trimmed.lastIndexOf("/"), trimmed.lastIndexOf("\\"));
  return slashIndex >= 0 ? trimmed.slice(slashIndex + 1) || trimmed : trimmed;
}

export function detectTrajectoryFormatFromPath(path: string): TrajectoryFormat | null {
  const lower = path.trim().toLowerCase();
  if (lower.endsWith(".zarr.zip")) return "zarr_zip";
  if (lower.endsWith(".zarr")) return "zarr_v2";
  if (lower.endsWith(".h5") || lower.endsWith(".hdf5")) return "hdf5";
  return null;
}

export function normalizeDiscretizationLabel(
  raw?: string | null,
  sourceKind?: AnalysisSource["kind"],
): RunDiscretizationLabel {
  const normalized = (raw ?? "").trim().toLowerCase();
  if (normalized === "fem") return "FEM";
  if (normalized === "fdm") return "FDM";
  if (normalized === "mixed") return "Mixed";
  if (
    normalized === "trajectory" ||
    normalized === "zarr" ||
    normalized === "hdf5" ||
    sourceKind === "standalone-file"
  ) {
    return "Zarr/H5";
  }
  if (sourceKind === "folder-batch") return "Mixed";
  return "FDM";
}

export function normalizeStatusLabel(raw?: string | null): string {
  const normalized = (raw ?? "").trim().toLowerCase();
  switch (normalized) {
    case "running":
    case "active":
      return "Running";
    case "partial":
      return "Partial";
    case "completed":
    case "ready":
    case "available":
      return "Ready";
    case "failed":
    case "error":
      return "Failed";
    case "readonly":
    case "read-only":
      return "Read-only";
    case "missing":
      return "Missing";
    default:
      return "Archived";
  }
}

export function sourceKindDisplayLabel(kind: AnalysisSource["kind"]): string {
  switch (kind) {
    case "active-study":
      return "Active Study";
    case "saved-run":
      return "Saved Run";
    case "folder-batch":
      return "Folder Batch";
    case "standalone-file":
      return "Trajectory File";
  }
}

export function categoryForSource(
  source: AnalysisSource,
  discretizationLabel: RunDiscretizationLabel,
  hasSweepMeta = false,
): Exclude<RunsFilterCategory, "all"> {
  if (source.kind === "standalone-file" || discretizationLabel === "Zarr/H5") {
    return "zarr-h5";
  }
  if (source.kind === "folder-batch" || hasSweepMeta) {
    return "sweeps";
  }
  if (discretizationLabel === "FEM") {
    return "fem";
  }
  return "fdm";
}

export function buildEntryFromAnalysisSource(
  source: AnalysisSource,
  meta?: {
    readonly status?: string;
    readonly sweepGroupKey?: string;
    readonly sweepParamName?: string;
    readonly sweepParamUnit?: string;
    readonly sweepParamValue?: number | string;
    readonly discretizationHint?: string | null;
  },
): RunShelfEntry {
  const rawDiscretization =
    source.kind === "active-study" || source.kind === "saved-run"
      ? (source.discretization ?? meta?.discretizationHint)
      : meta?.discretizationHint;
  const discretizationLabel = normalizeDiscretizationLabel(rawDiscretization, source.kind);
  const isSweep =
    source.kind === "folder-batch" ||
    Boolean(meta?.sweepGroupKey) ||
    meta?.sweepParamValue !== undefined;
  const category = categoryForSource(source, discretizationLabel, isSweep);

  if (source.kind === "active-study") {
    return {
      id: source.id,
      source,
      title: source.label || `Run ${source.runId}`,
      subtitle: `Session ${source.sessionId} · ${source.runId}`,
      category,
      sourceBadge: "Active Study",
      discretizationLabel,
      statusLabel: normalizeStatusLabel(meta?.status ?? source.status),
      runId: source.runId,
      provenance: {
        sourceKind: source.kind,
        sessionId: source.sessionId,
        runId: source.runId,
        status: normalizeStatusLabel(source.status),
        discretization: discretizationLabel,
      },
    };
  }

  if (source.kind === "saved-run") {
    return {
      id: source.id,
      source,
      title: source.label || source.runId,
      subtitle: source.folderPath ?? (source.projectId ? `Project ${source.projectId}` : source.runId),
      category,
      sourceBadge: source.projectId ? "Project Run" : "Saved Run",
      discretizationLabel,
      statusLabel: normalizeStatusLabel(meta?.status ?? "ready"),
      completedAt: source.completedAt,
      folderPath: source.folderPath,
      runId: source.runId,
      projectId: source.projectId,
      sweepGroupKey: meta?.sweepGroupKey,
      sweepParamName: meta?.sweepParamName,
      sweepParamUnit: meta?.sweepParamUnit,
      sweepParamValue: meta?.sweepParamValue,
      provenance: {
        sourceKind: source.kind,
        runId: source.runId,
        ...(source.projectId ? { projectId: source.projectId } : {}),
        ...(source.folderPath ? { folderPath: source.folderPath } : {}),
        ...(source.workspaceItemId ? { workspaceItemId: source.workspaceItemId } : {}),
        discretization: discretizationLabel,
      },
    };
  }

  if (source.kind === "folder-batch") {
    const memberCount = source.memberPaths.length;
    const sweepName = source.sweepParameter?.name ?? meta?.sweepParamName;
    const sweepUnit = source.sweepParameter?.unit ?? meta?.sweepParamUnit;
    return {
      id: source.id,
      source,
      title: source.label || basenameFromPath(source.rootPath),
      subtitle:
        sweepName
          ? `${memberCount} members · sweep ${sweepName}${sweepUnit ? ` [${sweepUnit}]` : ""}`
          : `${memberCount} members · ${source.rootPath}`,
      category: "sweeps",
      sourceBadge: "Folder Sweep",
      discretizationLabel,
      statusLabel: normalizeStatusLabel(meta?.status ?? "ready"),
      folderPath: source.rootPath,
      sweepParamName: sweepName,
      sweepParamUnit: sweepUnit,
      memberCount,
      provenance: {
        sourceKind: source.kind,
        rootPath: source.rootPath,
        memberCount,
        discoveryRevision: source.discoveryRevision,
        ...(sweepName ? { sweepParameter: sweepName } : {}),
      },
    };
  }

  return {
    id: source.id,
    source,
    title: source.label || basenameFromPath(source.path),
    subtitle: `${source.format} · ${source.path}`,
    category: "zarr-h5",
    sourceBadge: "Trajectory",
    discretizationLabel: "Zarr/H5",
    statusLabel: normalizeStatusLabel(meta?.status ?? "ready"),
    folderPath: resolveFolderPathForSource(source) ?? undefined,
    provenance: {
      sourceKind: source.kind,
      path: source.path,
      format: source.format,
      ...(source.arrayName ? { arrayName: source.arrayName } : {}),
    },
  };
}

export function buildSavedRunSourceFromFolder(
  folderPath: string,
  label?: string,
  discretization?: "fdm" | "fem",
  workspaceItemId?: string,
): SavedRunAnalysisSource {
  const cleanPath = folderPath.trim();
  const baseName = label?.trim() || basenameFromPath(cleanPath);
  return {
    kind: "saved-run",
    id: `saved-run:${cleanPath}`,
    runId: baseName,
    folderPath: cleanPath,
    ...(workspaceItemId ? { workspaceItemId } : {}),
    label: baseName,
    ...(discretization ? { discretization } : {}),
  };
}

export function buildStandaloneSourceFromPath(
  filePath: string,
  format?: TrajectoryFormat,
): StandaloneFileAnalysisSource {
  const cleanPath = filePath.trim();
  const resolvedFormat = format ?? detectTrajectoryFormatFromPath(cleanPath) ?? "zarr_v2";
  return {
    kind: "standalone-file",
    id: `standalone-file:${cleanPath}`,
    path: cleanPath,
    format: resolvedFormat,
    label: basenameFromPath(cleanPath),
  };
}

export function buildFolderBatchSourceFromScan(
  scan: TrajectoryFolderScanResponse,
  workspaceItemId?: string,
  discoveryRevision = 1,
): FolderBatchAnalysisSource {
  const rootPath = scan.root_path;
  const label = basenameFromPath(rootPath);
  const memberPaths = scan.members.map((member) => member.path);

  let sweepParameter: FolderSweepParameterSpec | undefined;
  if (scan.detected_sweep) {
    const values: (number | string)[] =
      scan.detected_sweep.values.length > 0
        ? scan.detected_sweep.values
        : scan.detected_sweep.labels ?? [];
    sweepParameter = {
      name: scan.detected_sweep.name,
      unit: scan.detected_sweep.unit,
      values,
    };
  }

  return {
    kind: "folder-batch",
    id: `folder-batch:${rootPath}`,
    rootPath,
    ...(workspaceItemId ? { workspaceItemId } : {}),
    label,
    memberPaths,
    ...(sweepParameter ? { sweepParameter } : {}),
    discoveryRevision,
  };
}

export function buildEntriesFromWorkspaceItems(
  items: readonly WorkspaceItemLike[],
): RunShelfEntry[] {
  const entries: RunShelfEntry[] = [];
  for (const item of items) {
    if (!item.path || item.kind === "script") continue;
    const meta = item.meta ?? {};
    const rawDiscretization =
      typeof meta.discretization === "string"
        ? meta.discretization
        : typeof meta.backend === "string"
          ? meta.backend
          : null;
    const discretization: "fdm" | "fem" | undefined =
      rawDiscretization?.toLowerCase() === "fem"
        ? "fem"
        : rawDiscretization?.toLowerCase() === "fdm"
          ? "fdm"
          : undefined;
    const trajFormat = detectTrajectoryFormatFromPath(item.path);
    if (trajFormat) {
      entries.push(
        buildEntryFromAnalysisSource(buildStandaloneSourceFromPath(item.path, trajFormat), {
          status: item.status,
        }),
      );
      continue;
    }

    const sweepGroupKey =
      typeof meta.sweep_group === "string" ? meta.sweep_group : undefined;
    const sweepParamName =
      typeof meta.sweep_param_name === "string" ? meta.sweep_param_name : undefined;
    const sweepParamUnit =
      typeof meta.sweep_param_unit === "string" ? meta.sweep_param_unit : undefined;
    const sweepParamValue =
      typeof meta.sweep_param_value === "number" || typeof meta.sweep_param_value === "string"
        ? meta.sweep_param_value
        : undefined;

    const source: SavedRunAnalysisSource = {
      kind: "saved-run",
      id: item.project_id ? `saved-run:${item.project_id}:${item.id}` : `saved-run:${item.path}`,
      runId: typeof meta.run_id === "string" ? meta.run_id : item.name || item.id,
      ...(item.project_id ? { projectId: item.project_id } : {}),
      folderPath: item.path,
      workspaceItemId: item.id,
      label: item.name || basenameFromPath(item.path),
      ...(discretization ? { discretization } : {}),
      ...(item.modified_at ? { completedAt: item.modified_at } : {}),
    };

    entries.push(
      buildEntryFromAnalysisSource(source, {
        status: item.status,
        sweepGroupKey,
        sweepParamName,
        sweepParamUnit,
        sweepParamValue,
      }),
    );
  }
  return entries;
}

export function buildEntriesFromProjectRuns(
  projectId: string,
  runs: readonly ProjectRunLike[],
): RunShelfEntry[] {
  return runs.map((run) => {
    const rawDisc = (run.discretization ?? "").toLowerCase();
    const discretization: "fdm" | "fem" | undefined =
      rawDisc === "fem" ? "fem" : rawDisc === "fdm" ? "fdm" : undefined;
    const source: SavedRunAnalysisSource = {
      kind: "saved-run",
      id: `saved-run:${projectId}:${run.run_id}`,
      runId: run.run_id,
      projectId,
      ...(run.folder_path ? { folderPath: run.folder_path } : {}),
      label: run.label?.trim() || run.run_id,
      ...(discretization ? { discretization } : {}),
      ...(run.completed_at ? { completedAt: run.completed_at } : {}),
    };
    return buildEntryFromAnalysisSource(source, {
      status: run.catalog_state ?? "ready",
      sweepGroupKey: run.sweep_group ?? undefined,
      sweepParamName: run.sweep_param_name ?? undefined,
      sweepParamUnit: run.sweep_param_unit ?? undefined,
      sweepParamValue: run.sweep_param_value ?? undefined,
    });
  });
}

function isInternalModalFieldStorePath(path: string): boolean {
  const normalized = path.trim().replace(/\\/g, "/").toLowerCase();
  return (
    normalized.endsWith("/mode_fields.zarr") ||
    normalized === "mode_fields.zarr" ||
    normalized.includes("/mode_fields.zarr/") ||
    normalized.includes("/frequency_domain/") ||
    normalized.includes("/eigen/")
  );
}

export function buildEntriesFromTrajectorySummaries(
  trajectories: readonly TrajectoryFileSummary[],
): RunShelfEntry[] {
  return trajectories
    .filter((traj) => !isInternalModalFieldStorePath(traj.path))
    .map((traj) =>
      buildEntryFromAnalysisSource(
        buildStandaloneSourceFromPath(traj.path, traj.format),
        { status: "ready" },
      ),
    );
}

export function buildMemberEntriesFromFolderBatch(
  batch: FolderBatchAnalysisSource,
): RunShelfEntry[] {
  const paramName = batch.sweepParameter?.name ?? "Index";
  const paramUnit = batch.sweepParameter?.unit ?? "";
  return batch.memberPaths.map((memberPath, index) => {
    const format = detectTrajectoryFormatFromPath(memberPath);
    const paramValue = batch.sweepParameter?.values[index] ?? index + 1;
    const source: AnalysisSource = format
      ? buildStandaloneSourceFromPath(memberPath, format)
      : buildSavedRunSourceFromFolder(memberPath);
    return buildEntryFromAnalysisSource(source, {
      sweepGroupKey: batch.id,
      sweepParamName: paramName,
      sweepParamUnit: paramUnit,
      sweepParamValue: paramValue,
    });
  });
}

function compareSweepValues(a: number | string | undefined, b: number | string | undefined): number {
  if (typeof a === "number" && typeof b === "number") return a - b;
  const numA = Number(a);
  const numB = Number(b);
  if (Number.isFinite(numA) && Number.isFinite(numB)) return numA - numB;
  return String(a ?? "").localeCompare(String(b ?? ""));
}

function matchesSearch(entry: RunShelfEntry, needle: string): boolean {
  if (!needle) return true;
  const haystack = [
    entry.title,
    entry.subtitle,
    entry.runId ?? "",
    entry.folderPath ?? "",
    entry.projectId ?? "",
    entry.discretizationLabel,
    entry.sourceBadge,
    entry.sweepParamName ?? "",
    entry.sweepParamValue !== undefined ? String(entry.sweepParamValue) : "",
  ]
    .join(" ")
    .toLowerCase();
  return haystack.includes(needle);
}

function matchesFilter(
  category: Exclude<RunsFilterCategory, "all">,
  discretizationLabel: RunDiscretizationLabel,
  filter: RunsFilterCategory,
  isSweep: boolean,
): boolean {
  if (filter === "all") return true;
  if (filter === "fem") return discretizationLabel === "FEM";
  if (filter === "fdm") return discretizationLabel === "FDM";
  if (filter === "sweeps") return isSweep || category === "sweeps";
  if (filter === "zarr-h5") return category === "zarr-h5" || discretizationLabel === "Zarr/H5";
  return true;
}

/**
 * Deduplicates entries, collapses multi-run sweeps into 1 scrubbable SweepGroupCard
 * (including `folder-batch` sources with >= 2 members), and applies flat search +
 * filter pills without ever producing `contract gap` nodes or wiping entries on selection.
 */
export function groupAndFilterRunsShelf(
  entries: readonly RunShelfEntry[],
  options: RunsShelfFilterOptions,
): readonly RunsShelfItem[] {
  const needle = options.search.trim().toLowerCase();
  const dedupedById = new Map<string, RunShelfEntry>();
  for (const entry of entries) {
    if (!dedupedById.has(entry.source.id)) {
      dedupedById.set(entry.source.id, entry);
    }
  }

  const sweepBuckets = new Map<string, RunShelfEntry[]>();
  const standaloneEntries: RunShelfEntry[] = [];

  for (const entry of dedupedById.values()) {
    if (entry.source.kind === "folder-batch") {
      standaloneEntries.push(entry);
      continue;
    }
    if (entry.sweepGroupKey) {
      const bucket = sweepBuckets.get(entry.sweepGroupKey) ?? [];
      bucket.push(entry);
      sweepBuckets.set(entry.sweepGroupKey, bucket);
    } else {
      standaloneEntries.push(entry);
    }
  }

  const items: RunsShelfItem[] = [];

  for (const entry of standaloneEntries) {
    if (entry.source.kind === "folder-batch" && entry.source.memberPaths.length >= 2) {
      const memberEntries = buildMemberEntriesFromFolderBatch(entry.source);
      const groupMatchesSearch =
        !needle ||
        matchesSearch(entry, needle) ||
        memberEntries.some((m) => matchesSearch(m, needle));
      const groupMatchesFilter = matchesFilter(
        "sweeps",
        entry.discretizationLabel,
        options.filter,
        true,
      );
      if (groupMatchesSearch && groupMatchesFilter) {
        items.push({
          kind: "sweep-group",
          id: entry.source.id,
          label: entry.title,
          paramName: entry.source.sweepParameter?.name ?? "Member",
          paramUnit: entry.source.sweepParameter?.unit ?? "",
          entries: memberEntries,
          folderBatchSource: entry.source,
          discretizationLabel: entry.discretizationLabel,
          category: "sweeps",
        });
      }
      continue;
    }

    if (
      matchesSearch(entry, needle) &&
      matchesFilter(
        entry.category,
        entry.discretizationLabel,
        options.filter,
        entry.source.kind === "folder-batch",
      )
    ) {
      items.push({ kind: "single", entry });
    }
  }

  for (const [groupKey, groupEntries] of sweepBuckets.entries()) {
    if (groupEntries.length < 2) {
      const only = groupEntries[0];
      if (
        only &&
        matchesSearch(only, needle) &&
        matchesFilter(only.category, only.discretizationLabel, options.filter, false)
      ) {
        items.push({ kind: "single", entry: only });
      }
      continue;
    }

    const sorted = [...groupEntries].sort((a, b) =>
      compareSweepValues(a.sweepParamValue, b.sweepParamValue),
    );
    const first = sorted[0];
    if (!first) continue;
    const paramName = first.sweepParamName ?? "Parameter";
    const paramUnit = first.sweepParamUnit ?? "";
    const hasFem = sorted.some((e) => e.discretizationLabel === "FEM");
    const hasFdm = sorted.some((e) => e.discretizationLabel === "FDM");
    const discretizationLabel: RunDiscretizationLabel =
      hasFem && hasFdm ? "Mixed" : first.discretizationLabel;

    const rootPath = first.folderPath
      ? first.folderPath.replace(/[\\/][^\\/]+$/, "") || first.folderPath
      : `/${groupKey}`;
    const folderBatchSource: FolderBatchAnalysisSource = {
      kind: "folder-batch",
      id: `folder-batch:sweep:${groupKey}`,
      rootPath,
      label: groupKey,
      memberPaths: sorted.map((e) => e.folderPath ?? e.runId ?? e.id),
      sweepParameter: {
        name: paramName,
        unit: paramUnit,
        values: sorted.map((e, idx) => e.sweepParamValue ?? idx + 1),
      },
      discoveryRevision: 1,
    };

    const groupMatchesSearch =
      !needle ||
      groupKey.toLowerCase().includes(needle) ||
      paramName.toLowerCase().includes(needle) ||
      sorted.some((e) => matchesSearch(e, needle));
    const groupMatchesFilter = matchesFilter("sweeps", discretizationLabel, options.filter, true);

    if (groupMatchesSearch && groupMatchesFilter) {
      items.push({
        kind: "sweep-group",
        id: folderBatchSource.id,
        label: groupKey,
        paramName,
        paramUnit,
        entries: sorted,
        folderBatchSource,
        discretizationLabel,
        category: "sweeps",
      });
    }
  }

  return items;
}

/**
 * Client-side mirror of Call C host path validation:
 * allows explicit absolute host paths, rejects empty strings, control chars,
 * relative paths, and `..` parent traversal segments.
 */
export function validateHostPathInput(rawPath: string): HostPathValidationResult {
  const normalized = rawPath.trim();
  if (!normalized) {
    return { valid: false, normalized: "", error: "Enter an absolute host path." };
  }
  if (/[\u0000-\u001f\u007f]/.test(normalized)) {
    return { valid: false, normalized, error: "Path cannot contain control characters." };
  }
  const segments = normalized.split(/[\\/]+/);
  if (segments.includes("..")) {
    return {
      valid: false,
      normalized,
      error: "Parent-directory traversal ('..') is rejected. Use a canonical absolute path.",
    };
  }
  const isAbsoluteUnix = normalized.startsWith("/");
  const isAbsoluteWindows = /^[A-Za-z]:[\\/]/.test(normalized);
  if (!isAbsoluteUnix && !isAbsoluteWindows) {
    return {
      valid: false,
      normalized,
      error: "Path must be an absolute host path (starting with '/' or a drive letter).",
    };
  }
  return { valid: true, normalized, error: null };
}

const BROWSE_KIND_RANK: Readonly<Record<WorkspaceBrowseEntry["kind"], number>> = {
  run_dir: 0,
  dir: 1,
  zarr: 2,
  hdf5: 3,
  file: 4,
};

export function sortBrowseEntries(
  entries: readonly WorkspaceBrowseEntry[],
): WorkspaceBrowseEntry[] {
  return [...entries].sort((left, right) => {
    const rankDiff = (BROWSE_KIND_RANK[left.kind] ?? 9) - (BROWSE_KIND_RANK[right.kind] ?? 9);
    if (rankDiff !== 0) return rankDiff;
    return left.name.localeCompare(right.name);
  });
}

export type BrowseSelectionAction =
  | "navigate-dir"
  | "open-folder-batch"
  | "open-saved-run"
  | "open-standalone-file"
  | "unsupported";

export function classifyBrowseEntrySelection(
  entry: WorkspaceBrowseEntry,
  mode: "folder" | "file" | "any",
): BrowseSelectionAction {
  if (!entry.readable) return "unsupported";
  if (entry.kind === "zarr" || entry.kind === "hdf5") {
    return mode === "folder" ? "unsupported" : "open-standalone-file";
  }
  if (entry.kind === "run_dir") {
    return mode === "file" ? "navigate-dir" : "open-saved-run";
  }
  if (entry.kind === "dir") {
    return "navigate-dir";
  }
  const trajFormat = detectTrajectoryFormatFromPath(entry.path);
  if (trajFormat && mode !== "folder") {
    return "open-standalone-file";
  }
  return "unsupported";
}

export async function resolveDirectoryDialogSelection(
  input: DirectoryDialogSelectionInput,
): Promise<OpenAnalyzeForSourceInput> {
  const targetPath = input.targetPath.trim();
  const entry = input.entry ?? null;
  const detectedFormat = detectTrajectoryFormatFromPath(targetPath);

  if (
    entry?.kind === "zarr" ||
    entry?.kind === "hdf5" ||
    (input.mode === "file" && detectedFormat !== null) ||
    (input.mode === "any" && detectedFormat !== null)
  ) {
    const format: TrajectoryFormat =
      entry?.kind === "hdf5"
        ? "hdf5"
        : detectedFormat ?? "zarr_v2";
    const source = buildStandaloneSourceFromPath(targetPath, format);
    return {
      source,
      moduleId: "analysis.fft-spectrum",
    };
  }

  const doScan =
    input.scanFolder ??
    ((folderPath: string) =>
      scanTrajectoryFolder(
        { folder_path: folderPath, recursive: true },
        input.client ?? { sessionless: true, ...input.clientOptions },
      ));

  let scan: TrajectoryFolderScanResponse | null = null;
  try {
    scan = await doScan(targetPath);
  } catch {
    scan = null;
  }

  if (scan && (scan.members.length > 0 || scan.detected_sweep != null)) {
    const isSingleRunDir =
      entry?.kind === "run_dir" &&
      scan.members.length <= 1 &&
      scan.detected_sweep == null &&
      scan.members.every((m: FolderScanMember) => m.kind === "run_dir");
    if (isSingleRunDir) {
      const discRaw = scan.members[0]?.discretization?.toLowerCase();
      const discretization = discRaw === "fem" ? "fem" : discRaw === "fdm" ? "fdm" : undefined;
      return {
        source: buildSavedRunSourceFromFolder(targetPath, undefined, discretization),
      };
    }
    const batchSource = buildFolderBatchSourceFromScan(scan);
    return {
      source: batchSource,
    };
  }

  if (entry?.kind === "run_dir") {
    return {
      source: buildSavedRunSourceFromFolder(targetPath),
    };
  }

  const fallbackBatch: FolderBatchAnalysisSource = {
    kind: "folder-batch",
    id: `folder-batch:${targetPath}`,
    rootPath: targetPath,
    label: basenameFromPath(targetPath),
    memberPaths: [],
    discoveryRevision: 1,
  };
  return {
    source: fallbackBatch,
  };
}

export function buildRunsProvenanceSnapshot(
  source: AnalysisSource | null,
  datasets: readonly AnalysisDatasetDescriptor[],
  derivedDatasets: readonly DerivedDataset[],
): Readonly<Record<string, string>> {
  if (!source) {
    return {
      Status: "No source selected",
      Datasets: "0",
      Derived: "0",
    };
  }

  const disc = normalizeDiscretizationLabel(
    source.kind === "active-study" || source.kind === "saved-run" ? source.discretization : null,
    source.kind,
  );
  const folder = resolveFolderPathForSource(source);

  return {
    "Source ID": source.id,
    "Source Kind": sourceKindDisplayLabel(source.kind),
    Discretization: disc,
    ...(source.kind === "active-study" || source.kind === "saved-run"
      ? { "Run ID": source.runId }
      : {}),
    ...(source.kind === "saved-run" && source.projectId
      ? { "Project ID": source.projectId }
      : {}),
    ...(folder ? { Folder: folder } : {}),
    ...(source.kind === "standalone-file"
      ? { File: source.path, Format: source.format }
      : {}),
    ...(source.kind === "folder-batch"
      ? {
          Members: String(source.memberPaths.length),
          ...(source.sweepParameter
            ? {
                Sweep: `${source.sweepParameter.name}${source.sweepParameter.unit ? ` [${source.sweepParameter.unit}]` : ""}`,
              }
            : {}),
        }
      : {}),
    "Available Datasets": String(datasets.length),
    "Derived Datasets": String(derivedDatasets.length),
  };
}

export function buildCompareMatrixRows(
  activeSource: AnalysisSource | null,
  pinnedSources: readonly AnalysisSource[],
  datasetsBySource: ReadonlyMap<string, readonly AnalysisDatasetDescriptor[]>,
): readonly CompareMatrixRow[] {
  const rows: CompareMatrixRow[] = [];
  const seen = new Set<string>();

  const pushSource = (source: AnalysisSource, role: "Active" | "Pinned") => {
    if (seen.has(source.id)) return;
    seen.add(source.id);
    const descriptors = datasetsBySource.get(source.id) ?? [];
    const uniqueKinds = Array.from(new Set(descriptors.map((d) => d.kind)));
    const derivedCount = descriptors.filter((d) => d.isDerived).length;
    const disc = normalizeDiscretizationLabel(
      source.kind === "active-study" || source.kind === "saved-run" ? source.discretization : null,
      source.kind,
    );
    const location =
      source.kind === "folder-batch"
        ? source.rootPath
        : source.kind === "standalone-file"
          ? source.path
          : source.kind === "saved-run"
            ? source.folderPath ?? source.projectId ?? source.runId
            : `Session ${source.sessionId}`;

    rows.push({
      sourceId: source.id,
      label: source.label,
      role,
      sourceKindLabel: sourceKindDisplayLabel(source.kind),
      discretizationLabel: disc,
      datasetCount: descriptors.length,
      derivedCount,
      datasetKinds: uniqueKinds,
      location,
      source,
    });
  };

  if (activeSource) pushSource(activeSource, "Active");
  for (const pinned of pinnedSources) {
    pushSource(pinned, "Pinned");
  }
  return rows;
}

export function preferredModuleForDataset(
  descriptor: AnalysisDatasetDescriptor,
): AnalyzeModuleId {
  const compatible = compatibleModulesForDatasetKind(descriptor.kind);
  return compatible[0] ?? "analysis.runs";
}

export function exportRunsCatalogJson(
  activeSource: AnalysisSource | null,
  pinnedSources: readonly AnalysisSource[],
  datasets: readonly AnalysisDatasetDescriptor[],
  derivedDatasets: readonly DerivedDataset[],
): string {
  return JSON.stringify(
    {
      schema_version: "1",
      exported_at: new Date().toISOString(),
      active_source: activeSource,
      pinned_compare_sources: pinnedSources,
      datasets,
      derived_datasets: derivedDatasets.map((d) => ({
        id: d.id,
        cacheKey: d.cacheKey,
        label: d.label,
        datasetKind: d.datasetKind,
        compatibleModules: d.compatibleModules,
        recipe: d.recipe,
        persistedArtifactPath: d.persistedArtifactPath ?? null,
        createdAtIso: d.createdAtIso,
      })),
    },
    null,
    2,
  );
}

export function generateRunsReproPythonScript(source: AnalysisSource | null): string {
  if (!source) {
    return [
      "# Select a simulation run, folder batch, or trajectory to generate a loader script.",
      "import pathlib",
    ].join("\n");
  }
  if (source.kind === "standalone-file") {
    if (source.format === "hdf5") {
      return [
        "import h5py",
        "import numpy as np",
        "",
        `PATH = ${JSON.stringify(source.path)}`,
        'with h5py.File(PATH, "r") as handle:',
        "    print('Datasets:', list(handle.keys()))",
      ].join("\n");
    }
    return [
      "import zarr",
      "import numpy as np",
      "",
      `PATH = ${JSON.stringify(source.path)}`,
      'root = zarr.open(PATH, mode="r")',
      "print(root.tree())",
    ].join("\n");
  }
  if (source.kind === "folder-batch") {
    return [
      "import pathlib",
      "",
      `ROOT = pathlib.Path(${JSON.stringify(source.rootPath)})`,
      `MEMBERS = ${JSON.stringify(source.memberPaths, null, 2)}`,
      "print(f'Folder batch: {ROOT} ({len(MEMBERS)} members)')",
      "for member in MEMBERS:",
      "    print(' -', member)",
    ].join("\n");
  }
  const folder = resolveFolderPathForSource(source) ?? source.runId;
  return [
    "import json",
    "import pathlib",
    "",
    `RUN_DIR = pathlib.Path(${JSON.stringify(folder)})`,
    'manifest_path = RUN_DIR / "manifest.json"',
    "if manifest_path.exists():",
    "    manifest = json.loads(manifest_path.read_text())",
    "    print('Run manifest keys:', sorted(manifest.keys()))",
    "else:",
    "    print('Run directory:', RUN_DIR)",
  ].join("\n");
}

function resolveBrowserStorage(explicit?: StorageLike): StorageLike | null {
  if (explicit) return explicit;
  try {
    if (typeof globalThis !== "undefined" && "localStorage" in globalThis && globalThis.localStorage) {
      return globalThis.localStorage;
    }
  } catch {
    return null;
  }
  return null;
}

function recentFoldersStorageKey(apiBaseUrl?: string | null): string {
  const normalized = apiBaseUrl?.trim().replace(/\/+$/, "");
  return normalized
    ? `${RECENT_FOLDERS_STORAGE_KEY}::${normalized}`
    : RECENT_FOLDERS_STORAGE_KEY;
}

export function loadRecentFoldersFromStorage(
  explicit?: StorageLike,
  apiBaseUrl?: string | null,
): RecentFolderEntry[] {
  const storage = resolveBrowserStorage(explicit);
  if (!storage) return [];
  const raw = storage.getItem(recentFoldersStorageKey(apiBaseUrl));
  if (!raw) return [];
  try {
    const parsed = JSON.parse(raw) as unknown;
    if (!Array.isArray(parsed)) return [];
    return parsed.filter(
      (item): item is RecentFolderEntry =>
        Boolean(item) &&
        typeof item === "object" &&
        typeof (item as RecentFolderEntry).path === "string" &&
        typeof (item as RecentFolderEntry).label === "string",
    );
  } catch {
    return [];
  }
}

export function saveRecentFolderToStorage(
  entry: RecentFolderEntry,
  explicit?: StorageLike,
  apiBaseUrl?: string | null,
): RecentFolderEntry[] {
  const existing = loadRecentFoldersFromStorage(explicit, apiBaseUrl).filter(
    (item) => item.path !== entry.path,
  );
  const next = [entry, ...existing].slice(0, MAX_RECENT_FOLDERS);
  const storage = resolveBrowserStorage(explicit);
  if (storage) {
    try {
      storage.setItem(recentFoldersStorageKey(apiBaseUrl), JSON.stringify(next));
    } catch {
      // Quota errors never block opening a folder.
    }
  }
  return next;
}

export function mergeRecentFolders(
  workspaceItems: readonly WorkspaceItemLike[],
  stored: readonly RecentFolderEntry[],
): RecentFolderEntry[] {
  const merged = new Map<string, RecentFolderEntry>();
  for (const entry of stored) {
    merged.set(entry.path, entry);
  }
  for (const item of workspaceItems) {
    if (!item.path || merged.has(item.path)) continue;
    const isTrajectory = detectTrajectoryFormatFromPath(item.path) !== null;
    merged.set(item.path, {
      path: item.path,
      label: item.name || basenameFromPath(item.path),
      kind: isTrajectory ? "trajectory" : item.kind === "result" ? "result" : "folder",
      lastUsedAt: item.last_used_at ?? item.modified_at ?? undefined,
      workspaceItemId: item.id,
    });
  }
  return Array.from(merged.values()).slice(0, MAX_RECENT_FOLDERS);
}

/**
 * Lightweight store for user-opened sessionless sources (folders, sweeps, standalone files)
 * so opening via DirectoryBrowserDialog immediately appears in Runs & Sweeps shelf.
 */
type ShelfListener = () => void;

export class RunsShelfRegistry {
  private entries: readonly RunShelfEntry[] = [];
  private readonly listeners = new Set<ShelfListener>();

  getEntries(): readonly RunShelfEntry[] {
    return this.entries;
  }

  addSource(source: AnalysisSource): void {
    const entry = buildEntryFromAnalysisSource(source);
    const filtered = this.entries.filter((item) => item.source.id !== source.id);
    this.entries = [entry, ...filtered];
    this.notify();
  }

  clear(): void {
    if (this.entries.length === 0) return;
    this.entries = [];
    this.notify();
  }

  subscribe(listener: ShelfListener): () => void {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  }

  private notify(): void {
    for (const listener of this.listeners) {
      listener();
    }
  }
}

export const runsShelfRegistry = new RunsShelfRegistry();

export function summarizeCapabilitiesFlags(
  capabilities: AnalysisSourceCapabilities | null,
): readonly { readonly label: string; readonly value: string }[] {
  if (!capabilities) {
    return [
      { label: "Discretization", value: "Inspecting" },
      { label: "Spatial 2D / 3D", value: "Pending" },
    ];
  }
  return [
    {
      label: "Discretization",
      value: normalizeDiscretizationLabel(capabilities.discretization),
    },
    {
      label: "Spatial 2D",
      value: capabilities.supportsSpatial2D ? "Available" : "Unavailable",
    },
    {
      label: "Spatial 3D",
      value: capabilities.supportsSpatial3D ? "Available" : "Unavailable",
    },
    {
      label: "Multi-Run Compare",
      value: capabilities.supportsComparison ? "Enabled" : "Single-run",
    },
    {
      label: "Completeness",
      value: capabilities.isPartial ? "Partial" : "Complete",
    },
    {
      label: "Analytic Model",
      value: capabilities.hasMaterialParamsForAnalytic ? "Ready" : "Manual params",
    },
  ];
}
