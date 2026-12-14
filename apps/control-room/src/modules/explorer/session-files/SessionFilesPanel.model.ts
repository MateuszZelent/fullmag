import type { SessionFileEntryResource } from "@/kernel/api/apiTypes";
import { formatByteSize } from "@/shared/files/ServerFileBrowserDialog.model";

export type SessionUploadPolicyChoice = "fail" | "auto_rename" | "overwrite";

export type SessionUploadItemStatus =
  | "queued"
  | "uploading"
  | "done"
  | "conflict"
  | "error"
  | "cancelled";

export interface SessionUploadQueueItem {
  readonly error: string | null;
  readonly file: File;
  readonly fileName: string;
  readonly fraction: number | null;
  readonly id: string;
  readonly loaded: number;
  readonly savedRelativePath: string | null;
  readonly sizeBytes: number;
  readonly status: SessionUploadItemStatus;
  readonly targetDir: string;
  readonly total: number | null;
}

export interface SessionFilesBreadcrumb {
  readonly isCurrent: boolean;
  readonly label: string;
  readonly relPath: string;
}

export type SessionFileWorkspaceActionKind =
  | "import-stl"
  | "bind-script"
  | "open-project"
  | "load-field-state";

export interface SessionFileWorkspaceAction {
  readonly kind: SessionFileWorkspaceActionKind;
  readonly label: string;
}

export function buildSessionBreadcrumbs(
  currentRelPath: string,
): readonly SessionFilesBreadcrumb[] {
  const cleaned = cleanRelativeSessionPath(currentRelPath);
  if (!cleaned) {
    return [{ isCurrent: true, label: ".", relPath: "" }];
  }
  const parts = cleaned.split("/").filter((segment) => segment.length > 0);
  const segments: SessionFilesBreadcrumb[] = [
    { isCurrent: parts.length === 0, label: ".", relPath: "" },
  ];
  let running = "";
  parts.forEach((part, index) => {
    running = running ? `${running}/${part}` : part;
    segments.push({
      isCurrent: index === parts.length - 1,
      label: part,
      relPath: running,
    });
  });
  return segments;
}

export function cleanRelativeSessionPath(relPath: string): string {
  const unified = relPath.trim().replace(/\\/g, "/").replace(/^\/+|\/+$/g, "");
  if (unified === ".") return "";
  return unified;
}

export function joinSessionRelPath(dirRelPath: string, childName: string): string {
  const base = cleanRelativeSessionPath(dirRelPath);
  const child = childName.trim().replace(/^[\\/]+|[\\/]+$/g, "");
  if (!base) return child;
  if (!child) return base;
  return `${base}/${child}`;
}

export function validateSessionUploadSize(
  file: Pick<File, "name" | "size">,
  maxUploadBytes: number,
): string | null {
  if (maxUploadBytes > 0 && file.size > maxUploadBytes) {
    return `"${file.name}" (${formatByteSize(file.size)}) exceeds the server upload limit of ${formatByteSize(maxUploadBytes)}.`;
  }
  return null;
}

export function resolveSessionFileWorkspaceAction(
  entry: Pick<SessionFileEntryResource, "kind" | "name">,
): SessionFileWorkspaceAction | null {
  if (entry.kind === "dir") return null;
  const lower = entry.name.toLowerCase();
  if (lower.endsWith(".stl") || lower.endsWith(".msh") || lower.endsWith(".mesh.json")) {
    return { kind: "import-stl", label: "Import geometry" };
  }
  if (lower.endsWith(".py")) {
    return { kind: "bind-script", label: "Bind script" };
  }
  if (lower.endsWith(".fms")) {
    return { kind: "open-project", label: "Open project" };
  }
  if (
    lower.endsWith(".ovf") ||
    lower.endsWith(".h5") ||
    lower.endsWith(".hdf5") ||
    lower.endsWith(".zarr.zip") ||
    lower.endsWith(".field-state.json")
  ) {
    return { kind: "load-field-state", label: "Load field state" };
  }
  return null;
}
