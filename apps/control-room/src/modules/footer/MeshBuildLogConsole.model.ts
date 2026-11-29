import type { MeshJobsLogRow } from "./meshJobsModel";

export interface MeshBuildLogConsoleFilters {
  level: "all" | "debug" | "error" | "info" | "warn";
  query: string;
  source: "all" | "gmsh" | "mesh";
}

function rowSourceMatches(row: MeshJobsLogRow, source: MeshBuildLogConsoleFilters["source"]): boolean {
  if (source === "all") return true;
  if (row.source?.toLowerCase() === source) return true;
  const message = row.message.toLowerCase();
  if (source === "gmsh") return message.includes("gmsh");
  return (
    message.includes("mesh") ||
    message.includes("meshing") ||
    message.includes("remesh")
  );
}

export function filterMeshBuildLogRows(
  rows: readonly MeshJobsLogRow[],
  filters: MeshBuildLogConsoleFilters,
): MeshJobsLogRow[] {
  const query = filters.query.trim().toLowerCase();
  return rows.filter((row) => {
    if (filters.level !== "all" && row.level.toLowerCase() !== filters.level) {
      return false;
    }
    if (!rowSourceMatches(row, filters.source)) return false;
    if (query.length === 0) return true;
    const haystack = [
      row.message,
      row.source ?? "",
      row.phaseId ?? "",
      row.commandId ?? "",
      row.level,
      row.time,
    ].join(" ").toLowerCase();
    return haystack.includes(query);
  });
}

export interface MeshBuildLogLevelCounts {
  all: number;
  debug: number;
  error: number;
  info: number;
  warn: number;
}

export function countMeshBuildLogLevels(
  rows: readonly MeshJobsLogRow[],
): MeshBuildLogLevelCounts {
  const counts: MeshBuildLogLevelCounts = {
    all: rows.length,
    debug: 0,
    error: 0,
    info: 0,
    warn: 0,
  };
  for (const row of rows) {
    const level = row.level.trim().toLowerCase();
    if (level === "error") counts.error += 1;
    else if (level === "warn" || level === "warning") counts.warn += 1;
    else if (level === "info") counts.info += 1;
    else if (level === "debug") counts.debug += 1;
  }
  return counts;
}

export function serializeMeshBuildLogRows(rows: readonly MeshJobsLogRow[]): string {
  return rows
    .map((row) => {
      const metadata = [row.source, row.phaseId, row.commandId]
        .filter((value) => value && value.trim().length > 0)
        .join("/");
      const suffix = metadata.length > 0 ? ` (${metadata})` : "";
      return `[${row.time}] ${row.level.toUpperCase()}${suffix} ${row.message}`;
    })
    .join("\n");
}

export function isLogScrolledToBottom(
  element: Pick<HTMLElement, "clientHeight" | "scrollHeight" | "scrollTop">,
  tolerancePx = 4,
): boolean {
  return (
    element.scrollHeight - element.scrollTop - element.clientHeight <= tolerancePx
  );
}
