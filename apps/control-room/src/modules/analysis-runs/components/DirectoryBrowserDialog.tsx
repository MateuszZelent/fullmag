"use client";

import { useCallback, useContext, useEffect, useMemo, useState, type FormEvent } from "react";
import {
  ArrowUp,
  Clock,
  Database,
  FileCode2,
  Folder,
  FolderOpen,
  HardDrive,
  RefreshCw,
} from "lucide-react";

import { KernelContext } from "@/kernel/KernelContext";
import { useOptionalCanUseLocalDesktopFs } from "@/kernel/runtime/useRuntimeContext";
import {
  OPEN_ANALYZE_FOR_SOURCE_COMMAND_ID,
  openAnalyzeForSource,
  type OpenAnalyzeForSourceInput,
} from "@/kernel/analysis";
import {
  browseWorkspaceDirectory,
  type TrajectoryPostprocessingClient,
  type WorkspaceBrowseEntry,
  type WorkspaceBrowseResponse,
} from "@/shared/domain/analysis/trajectoryPostprocessingApi";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/shared/ui/Dialog";
import { Input } from "@/shared/ui/Input";
import { cn } from "@/shared/utils/className";

import {
  basenameFromPath,
  classifyBrowseEntrySelection,
  loadRecentFoldersFromStorage,
  resolveDirectoryDialogSelection,
  runsShelfRegistry,
  saveRecentFolderToStorage,
  sortBrowseEntries,
  validateHostPathInput,
  type RecentFolderEntry,
} from "../runsAnalysisModel";

interface TauriWindowLike {
  readonly __TAURI__?: {
    readonly core?: {
      readonly invoke?: <T>(cmd: string, args?: Record<string, unknown>) => Promise<T>;
    };
  };
}

function getTauriInvoke():
  | (<T>(cmd: string, args?: Record<string, unknown>) => Promise<T>)
  | null {
  const invoke = (globalThis as unknown as TauriWindowLike).__TAURI__?.core?.invoke;
  return typeof invoke === "function" ? invoke : null;
}

export interface DirectoryBrowserDialogProps {
  readonly open: boolean;
  readonly onOpenChange: (open: boolean) => void;
  /** `"folder"` opens simulation folders/batches; `"file"` targets `.zarr`/`.h5`; `"any"` allows both. */
  readonly mode?: "folder" | "file" | "any";
  readonly initialPath?: string | null;
  readonly recentFolders?: readonly RecentFolderEntry[];
  readonly client?: TrajectoryPostprocessingClient;
  readonly browseDirectory?: (
    path?: string | null,
    signal?: AbortSignal,
  ) => Promise<WorkspaceBrowseResponse>;
  readonly onOpenSource?: (input: OpenAnalyzeForSourceInput) => Promise<void> | void;
}

function formatEntryBytes(sizeBytes?: number | null): string {
  if (sizeBytes == null || !Number.isFinite(sizeBytes) || sizeBytes < 0) return "";
  if (sizeBytes < 1024) return `${sizeBytes}\u2009B`;
  if (sizeBytes < 1024 * 1024) return `${(sizeBytes / 1024).toFixed(1)}\u2009KB`;
  if (sizeBytes < 1024 * 1024 * 1024) {
    return `${(sizeBytes / (1024 * 1024)).toFixed(1)}\u2009MB`;
  }
  return `${(sizeBytes / (1024 * 1024 * 1024)).toFixed(2)}\u2009GB`;
}

function entryBadgeLabel(kind: WorkspaceBrowseEntry["kind"]): string {
  switch (kind) {
    case "run_dir":
      return "Simulation";
    case "dir":
      return "Folder";
    case "zarr":
      return "Zarr";
    case "hdf5":
      return "HDF5";
    case "file":
      return "File";
  }
}

export function DirectoryBrowserDialog({
  open,
  onOpenChange,
  mode = "folder",
  initialPath = null,
  recentFolders,
  client,
  browseDirectory,
  onOpenSource,
}: DirectoryBrowserDialogProps) {
  const kernel = useContext(KernelContext);
  const apiBaseUrl = kernel?.api?.getBaseUrl() ?? null;
  const [currentPath, setCurrentPath] = useState<string>(initialPath ?? "");
  const [parentPath, setParentPath] = useState<string | null>(null);
  const [pathInput, setPathInput] = useState<string>(initialPath ?? "");
  const [entries, setEntries] = useState<WorkspaceBrowseEntry[]>([]);
  const [selectedEntry, setSelectedEntry] = useState<WorkspaceBrowseEntry | null>(null);
  const [manualLoading, setManualLoading] = useState(false);
  const [submitting, setSubmitting] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [storedRecents, setStoredRecents] = useState<RecentFolderEntry[]>(() =>
    loadRecentFoldersFromStorage(undefined, apiBaseUrl),
  );

  // Strictly gated by fail-closed canUseLocalDesktopFs — never shown or invoked in remote/web mode.
  const hasNativeTauriPicker = useOptionalCanUseLocalDesktopFs();

  const mergedRecents = useMemo(() => {
    const byPath = new Map<string, RecentFolderEntry>();
    for (const item of recentFolders ?? []) {
      byPath.set(item.path, item);
    }
    for (const item of storedRecents) {
      if (!byPath.has(item.path)) byPath.set(item.path, item);
    }
    return Array.from(byPath.values());
  }, [recentFolders, storedRecents]);

  const clientTarget = useMemo(
    () => client ?? { api: kernel?.api, sessionless: true },
    [client, kernel?.api],
  );

  const loadDirectory = useCallback(
    async (targetPath?: string | null, signal?: AbortSignal) => {
      setManualLoading(true);
      setError(null);
      try {
        const response = browseDirectory
          ? await browseDirectory(targetPath, signal)
          : await browseWorkspaceDirectory(targetPath, clientTarget, { signal });
        setCurrentPath(response.current_path);
        setPathInput(response.current_path);
        setParentPath(response.parent_path ?? null);
        setEntries(sortBrowseEntries(response.entries ?? []));
        setSelectedEntry(null);
      } catch (cause) {
        if (signal?.aborted) return;
        setError(
          cause instanceof Error
            ? cause.message
            : "Could not read directory contents from workspace host.",
        );
      } finally {
        if (!signal?.aborted) setManualLoading(false);
      }
    },
    [browseDirectory, clientTarget],
  );

  const [initialLoadedKey, setInitialLoadedKey] = useState<string | null>(null);
  const initialRequestKey = open ? `open:${initialPath ?? ""}` : null;
  const loading =
    manualLoading || (initialRequestKey !== null && initialLoadedKey !== initialRequestKey);

  useEffect(() => {
    if (!open || initialRequestKey === null) return;
    const controller = new AbortController();
    const requestKey = initialRequestKey;
    const requestPromise = browseDirectory
      ? browseDirectory(initialPath ?? null, controller.signal)
      : browseWorkspaceDirectory(initialPath ?? null, clientTarget, {
          signal: controller.signal,
        });
    void requestPromise
      .then((response) => {
        if (controller.signal.aborted) return;
        setCurrentPath(response.current_path);
        setPathInput(response.current_path);
        setParentPath(response.parent_path ?? null);
        setEntries(sortBrowseEntries(response.entries ?? []));
        setSelectedEntry(null);
        setError(null);
        setInitialLoadedKey(requestKey);
      })
      .catch((cause) => {
        if (controller.signal.aborted) return;
        setError(
          cause instanceof Error
            ? cause.message
            : "Could not read directory contents from workspace host.",
        );
        setInitialLoadedKey(requestKey);
      });
    return () => controller.abort();
  }, [browseDirectory, clientTarget, initialPath, initialRequestKey, open]);

  const dispatchOpenTarget = useCallback(
    async (targetPath: string, entry?: WorkspaceBrowseEntry | null) => {
      const validation = validateHostPathInput(targetPath);
      if (!validation.valid) {
        setError(validation.error);
        return;
      }
      setSubmitting(true);
      setError(null);
      try {
        const openInput = await resolveDirectoryDialogSelection({
          mode,
          targetPath: validation.normalized,
          entry,
          client,
          clientOptions: { api: kernel?.api, sessionless: true },
        });
        runsShelfRegistry.addSource(openInput.source);
        const nextRecents = saveRecentFolderToStorage(
          {
            path: validation.normalized,
            label: basenameFromPath(validation.normalized),
            kind:
              openInput.source.kind === "standalone-file"
                ? "trajectory"
                : openInput.source.kind === "saved-run"
                  ? "result"
                  : "folder",
            lastUsedAt: new Date().toISOString(),
          },
          undefined,
          apiBaseUrl,
        );
        setStoredRecents(nextRecents);

        if (onOpenSource) {
          await onOpenSource(openInput);
        } else {
          await openAnalyzeForSource(openInput, {
            ...(kernel?.analysisContext ? { analysisContext: kernel.analysisContext } : {}),
            ...(kernel?.derivedDatasets ? { derivedRegistry: kernel.derivedDatasets } : {}),
            ...(kernel?.api ? { api: kernel.api } : {}),
            ...(kernel?.layout ? { layout: kernel.layout } : {}),
          });
        }
        onOpenChange(false);
      } catch (cause) {
        setError(
          cause instanceof Error ? cause.message : "Failed to open selected path in Analyze.",
        );
      } finally {
        setSubmitting(false);
      }
    },
    [apiBaseUrl, client, kernel, mode, onOpenChange, onOpenSource],
  );

  const handlePathSubmit = useCallback(
    (event: FormEvent) => {
      event.preventDefault();
      const validation = validateHostPathInput(pathInput);
      if (!validation.valid) {
        setError(validation.error);
        return;
      }
      void loadDirectory(validation.normalized);
    },
    [loadDirectory, pathInput],
  );

  const handleEntryClick = useCallback(
    (entry: WorkspaceBrowseEntry) => {
      if (!entry.readable) return;
      setSelectedEntry(entry);
      setError(null);
    },
    [],
  );

  const handleEntryDoubleClick = useCallback(
    (entry: WorkspaceBrowseEntry) => {
      const action = classifyBrowseEntrySelection(entry, mode);
      if (action === "navigate-dir") {
        void loadDirectory(entry.path);
      } else if (
        action === "open-standalone-file" ||
        action === "open-saved-run" ||
        action === "open-folder-batch"
      ) {
        void dispatchOpenTarget(entry.path, entry);
      }
    },
    [dispatchOpenTarget, loadDirectory, mode],
  );

  const handleNativeTauriPick = useCallback(async () => {
    if (!hasNativeTauriPicker) return;
    const tauriInvoke = getTauriInvoke();
    if (!tauriInvoke) return;
    setError(null);
    try {
      const picked = await tauriInvoke<string | null>("pick_output_directory");
      if (picked) {
        setPathInput(picked);
        void loadDirectory(picked);
      }
    } catch (cause) {
      setError(
        cause instanceof Error
          ? cause.message
          : "Unable to open native directory dialog.",
      );
    }
  }, [hasNativeTauriPicker, loadDirectory]);

  const primaryActionPath = selectedEntry?.path ?? currentPath;
  const canConfirm =
    !submitting &&
    Boolean(primaryActionPath) &&
    (mode !== "file" ||
      (selectedEntry !== null &&
        classifyBrowseEntrySelection(selectedEntry, "file") === "open-standalone-file") ||
      validateHostPathInput(pathInput).valid);

  const dialogTitle =
    mode === "file"
      ? "Open Trajectory (.zarr / .h5)"
      : "Open Simulation Folder or Sweep Batch";
  const dialogDescription =
    mode === "file"
      ? "Browse host directories or enter an absolute path to open a .zarr, .zarr.zip, or .h5 trajectory directly in Analyze Studio."
      : "Browse host directories or enter an absolute path to open a saved FEM/FDM run or multi-run sweep folder without starting a live session.";

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent
        aria-label={dialogTitle}
        className="max-w-2xl border border-[var(--fm-border-default)] bg-[var(--fm-bg-panel)] text-[var(--fm-text-primary)] shadow-none"
        data-command-id={OPEN_ANALYZE_FOR_SOURCE_COMMAND_ID}
      >
        <DialogHeader>
          <DialogTitle className="flex items-center gap-2 text-fm-md font-semibold">
            <FolderOpen aria-hidden="true" className="h-4 w-4 text-[var(--fm-analyze-accent-text,var(--fm-mauve-text))]" />
            {dialogTitle}
          </DialogTitle>
          <DialogDescription className="text-fm-xs text-[var(--fm-text-muted)]">
            {dialogDescription}
          </DialogDescription>
        </DialogHeader>

        <div className="grid min-w-0 gap-3">
          <form className="flex min-w-0 items-center gap-2" onSubmit={handlePathSubmit}>
            <Input
              aria-label="Absolute host path"
              className="min-w-0 flex-1 font-mono text-fm-xs"
              placeholder={mode === "file" ? "/data/sim/trajectory.zarr" : "/data/sim/sweep_folder"}
              value={pathInput}
              onChange={(event) => {
                setPathInput(event.target.value);
                setError(null);
              }}
            />
            <Button disabled={loading} size="sm" type="submit" variant="secondary">
              Go
            </Button>
            {hasNativeTauriPicker ? (
              <Button
                disabled={loading || submitting}
                size="sm"
                type="button"
                variant="secondary"
                onClick={() => void handleNativeTauriPick()}
              >
                <HardDrive aria-hidden="true" className="mr-1 h-3.5 w-3.5" />
                Native Picker
              </Button>
            ) : null}
          </form>

          {mergedRecents.length > 0 ? (
            <section aria-label="Recent folders" className="grid min-w-0 gap-1.5">
              <div className="flex items-center gap-1.5 text-fm-xs font-medium text-[var(--fm-text-secondary)]">
                <Clock aria-hidden="true" className="h-3.5 w-3.5" />
                Recent folders
              </div>
              <div className="flex flex-wrap gap-1.5">
                {mergedRecents.slice(0, 6).map((recent) => (
                  <button
                    key={recent.path}
                    className="inline-flex max-w-full items-center gap-1.5 rounded border border-[var(--fm-border-default)] bg-[var(--fm-bg-surface)] px-2 py-1 text-fm-xs text-[var(--fm-text-secondary)] hover:bg-[var(--fm-bg-hover)] hover:text-[var(--fm-text-primary)]"
                    title={recent.path}
                    type="button"
                    onClick={() => {
                      if (recent.kind === "trajectory" && mode !== "folder") {
                        void dispatchOpenTarget(recent.path);
                      } else {
                        void loadDirectory(recent.path);
                      }
                    }}
                  >
                    <Folder aria-hidden="true" className="h-3 w-3 shrink-0 text-[var(--fm-analyze-accent-text,var(--fm-mauve-text))]" />
                    <span className="truncate">{recent.label}</span>
                  </button>
                ))}
              </div>
            </section>
          ) : null}

          <div className="grid min-w-0 gap-1.5 rounded border border-[var(--fm-border-default)] bg-[var(--fm-bg-surface)]">
            <div className="flex min-w-0 items-center justify-between gap-2 border-b border-[var(--fm-border-subtle)] px-2.5 py-1.5">
              <div className="flex min-w-0 items-center gap-1.5">
                <Button
                  aria-label="Parent directory"
                  disabled={loading || !parentPath}
                  size="sm"
                  type="button"
                  variant="ghost"
                  onClick={() => {
                    if (parentPath) void loadDirectory(parentPath);
                  }}
                >
                  <ArrowUp aria-hidden="true" className="h-3.5 w-3.5" />
                </Button>
                <span
                  className="min-w-0 truncate font-mono text-fm-xs text-[var(--fm-text-secondary)]"
                  title={currentPath || "Workspace root"}
                >
                  {currentPath || "Workspace root"}
                </span>
              </div>
              <Button
                aria-label="Refresh directory"
                disabled={loading}
                size="sm"
                type="button"
                variant="ghost"
                onClick={() => void loadDirectory(currentPath || null)}
              >
                <RefreshCw aria-hidden="true" className={cn("h-3.5 w-3.5", loading && "animate-spin")} />
              </Button>
            </div>

            <ul
              aria-label="Directory entries"
              className="m-0 max-h-64 list-none overflow-y-auto overscroll-contain p-1 [scrollbar-gutter:stable]"
            >
              {loading && entries.length === 0 ? (
                <li className="px-3 py-6 text-center text-fm-xs text-[var(--fm-text-muted)]" role="status">
                  Reading host directory…
                </li>
              ) : entries.length === 0 ? (
                <li className="px-3 py-6 text-center text-fm-xs text-[var(--fm-text-muted)]">
                  No subdirectories or supported trajectory files in this folder.
                </li>
              ) : (
                entries.map((entry) => {
                  const isSelected = selectedEntry?.path === entry.path;
                  const action = classifyBrowseEntrySelection(entry, mode);
                  const isSelectable = entry.readable && (action !== "unsupported" || entry.kind === "dir");
                  return (
                    <li key={entry.path} className="min-w-0">
                      <button
                        aria-disabled={!isSelectable || undefined}
                        aria-pressed={isSelected}
                        className={cn(
                          "flex w-full min-w-0 items-center gap-2 rounded px-2 py-1.5 text-left text-fm-xs transition-colors",
                          isSelected
                            ? "border border-[var(--fm-analyze-accent,var(--fm-chart-mauve))] bg-[var(--fm-analyze-accent-soft,var(--fm-bg-selected))] text-[var(--fm-text-primary)]"
                            : "border border-transparent text-[var(--fm-text-secondary)] hover:bg-[var(--fm-bg-hover)] hover:text-[var(--fm-text-primary)]",
                          !isSelectable && "cursor-not-allowed opacity-50",
                        )}
                        type="button"
                        onClick={() => handleEntryClick(entry)}
                        onDoubleClick={() => handleEntryDoubleClick(entry)}
                      >
                        {entry.kind === "dir" ? (
                          <Folder aria-hidden="true" className="h-3.5 w-3.5 shrink-0 text-[var(--fm-explorer-icon-folder)]" />
                        ) : entry.kind === "run_dir" ? (
                          <Database aria-hidden="true" className="h-3.5 w-3.5 shrink-0 text-[var(--fm-analyze-accent-text,var(--fm-mauve-text))]" />
                        ) : (
                          <FileCode2 aria-hidden="true" className="h-3.5 w-3.5 shrink-0 text-[var(--fm-chart-teal)]" />
                        )}
                        <span className="min-w-0 flex-1 truncate font-medium">
                          {entry.name}
                        </span>
                        {entry.size_bytes != null ? (
                          <span className="shrink-0 font-mono text-[11px] tabular-nums text-[var(--fm-text-muted)]">
                            {formatEntryBytes(entry.size_bytes)}
                          </span>
                        ) : null}
                        <Badge variant={entry.kind === "run_dir" ? "accent" : "secondary"}>
                          {entryBadgeLabel(entry.kind)}
                        </Badge>
                      </button>
                    </li>
                  );
                })
              )}
            </ul>
          </div>

          {error ? (
            <p className="m-0 rounded border border-[var(--fm-danger)] px-2.5 py-1.5 text-fm-xs text-[var(--fm-danger-text)]" role="alert">
              {error}
            </p>
          ) : null}
        </div>

        <DialogFooter className="flex items-center justify-between gap-2 pt-2">
          <div className="min-w-0 flex-1 truncate text-fm-xs text-[var(--fm-text-muted)]">
            {selectedEntry
              ? `Selected: ${selectedEntry.name}`
              : currentPath
                ? `Current folder: ${basenameFromPath(currentPath)}`
                : "Enter or select a host path"}
          </div>
          <div className="flex shrink-0 items-center gap-2">
            <Button
              disabled={submitting}
              size="sm"
              type="button"
              variant="ghost"
              onClick={() => onOpenChange(false)}
            >
              Cancel
            </Button>
            {selectedEntry?.kind === "dir" ? (
              <Button
                disabled={loading || submitting}
                size="sm"
                type="button"
                variant="secondary"
                onClick={() => void loadDirectory(selectedEntry.path)}
              >
                Enter Folder
              </Button>
            ) : null}
            <Button
              disabled={!canConfirm}
              size="sm"
              type="button"
              variant="primary"
              onClick={() => {
                const target =
                  selectedEntry?.path ??
                  (pathInput.trim() || currentPath);
                void dispatchOpenTarget(target, selectedEntry);
              }}
            >
              {submitting
                ? "Scanning…"
                : mode === "file"
                  ? "Open Trajectory"
                  : selectedEntry?.kind === "run_dir"
                    ? "Open Run Folder"
                    : "Open Folder / Batch"}
            </Button>
          </div>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
