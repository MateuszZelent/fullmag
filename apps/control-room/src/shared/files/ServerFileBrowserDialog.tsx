"use client";

import {
  ArrowUp,
  ArrowUpDown,
  Box,
  ChevronRight,
  Database,
  Download,
  File,
  FileArchive,
  FileCode2,
  FileSpreadsheet,
  FileText,
  Folder,
  FolderKanban,
  FolderOpen,
  FolderPlus,
  HardDrive,
  History,
  Pencil,
  RefreshCw,
  Search,
  Server,
  Trash2,
  Upload,
  Waves,
  X,
} from "lucide-react";
import {
  useCallback,
  useEffect,
  useId,
  useMemo,
  useRef,
  useState,
  type ChangeEvent,
  type FormEvent,
  type KeyboardEvent,
} from "react";

import type { ControlRoomApi } from "@/kernel/api/ControlRoomApi";
import type {
  ServerFsEntryKind,
  ServerFsEntryResource,
  ServerFsRootKind,
  ServerFsUploadResponse,
  StreamingUploadHandle,
} from "@/kernel/api/apiTypes";
import { useKernel } from "@/kernel/KernelContext";
import {
  useCanUseLocalDesktopFs,
  useIsRemoteBackend,
  useRuntimeContext,
} from "@/kernel/runtime/useRuntimeContext";
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from "@/shared/ui/AlertDialog";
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
import { EmptyState } from "@/shared/ui/EmptyState";
import { Input } from "@/shared/ui/Input";
import { Progress } from "@/shared/ui/Progress";
import { toast } from "@/shared/ui/toastStore";

import {
  buildRootAnchoredBreadcrumbs,
  entryKindLabel,
  filterAndSortEntries,
  formatByteSize,
  formatModifiedTime,
  isBundleDirectoryKind,
  isNavigableDirectoryEntry,
  joinServerPath,
  loadRecentServerLocations,
  matchesAcceptedExtensions,
  normalizeBrowserMode,
  normalizeComparablePath,
  recordRecentServerLocation,
  resolveSaveFileName,
  splitFileNameForDisplay,
  validateSingleSegmentName,
  type RecentServerLocation,
  type ServerEntrySortKey,
  type ServerFileBrowserDialogMode,
  type SortDirection,
} from "./ServerFileBrowserDialog.model";
import { useServerDirectoryResource } from "./useServerDirectoryResource";

export type { ServerFileBrowserDialogMode } from "./ServerFileBrowserDialog.model";

export interface ServerFileBrowserDialogSelection {
  readonly path: string;
  readonly name: string;
  readonly kind: ServerFsEntryKind | "new_file";
  readonly entry?: ServerFsEntryResource;
  readonly overwrite?: boolean;
  readonly overwriteConfirmed?: boolean;
  readonly forceReplaceDifferentProject?: boolean;
  readonly workspaceItemId?: string | null;
}

export interface ServerFileBrowserDialogProps {
  readonly open: boolean;
  readonly mode: ServerFileBrowserDialogMode;
  readonly api?: ControlRoomApi;
  readonly title?: string;
  readonly confirmLabel?: string;
  readonly initialPath?: string | null;
  readonly defaultFileName?: string | null;
  readonly defaultExtension?: string | null;
  readonly acceptExtensions?: readonly string[];
  readonly allowBundleDirs?: boolean;
  readonly allowUpload?: boolean;
  readonly allowCreateFolder?: boolean;
  readonly showHidden?: boolean;
  readonly sessionId?: string | null;
  readonly onOpenChange: (open: boolean) => void;
  readonly onConfirm?: (
    selection: ServerFileBrowserDialogSelection,
  ) => void | Promise<void>;
  /**
   * Optional desktop fallback callback. Rendered ONLY when
   * `useCanUseLocalDesktopFs() === true`.
   */
  readonly onRequestNativeSystemDialog?: () => void;
}

interface ActiveUploadState {
  readonly fileName: string;
  readonly fraction: number | null;
  readonly handle: StreamingUploadHandle<ServerFsUploadResponse>;
  readonly loaded: number;
  readonly total: number | null;
}

function entryIcon(kind: ServerFsEntryKind) {
  switch (kind) {
    case "dir":
      return <Folder size={15} aria-hidden="true" className="fm-file-browser__icon--dir" />;
    case "run_dir":
      return <FolderKanban size={15} aria-hidden="true" className="fm-file-browser__icon--bundle" />;
    case "zarr":
      return <Database size={15} aria-hidden="true" className="fm-file-browser__icon--bundle" />;
    case "project":
      return <FileArchive size={15} aria-hidden="true" className="fm-file-browser__icon--project" />;
    case "script":
      return <FileCode2 size={15} aria-hidden="true" className="fm-file-browser__icon--script" />;
    case "mesh":
      return <Box size={15} aria-hidden="true" className="fm-file-browser__icon--mesh" />;
    case "field_state":
      return <Waves size={15} aria-hidden="true" className="fm-file-browser__icon--field" />;
    case "hdf5":
      return <Database size={15} aria-hidden="true" className="fm-file-browser__icon--data" />;
    case "csv":
      return <FileSpreadsheet size={15} aria-hidden="true" className="fm-file-browser__icon--data" />;
    case "file":
      return <File size={15} aria-hidden="true" className="fm-file-browser__icon--file" />;
  }
}

function rootShortcutIcon(kind: ServerFsRootKind) {
  switch (kind) {
    case "current_session":
      return <FolderOpen size={14} aria-hidden="true" />;
    case "data_root":
      return <HardDrive size={14} aria-hidden="true" />;
    case "extra_data_root":
      return <Server size={14} aria-hidden="true" />;
    case "workspace_root":
      return <FileText size={14} aria-hidden="true" />;
  }
}

function formatHostLabel(baseUrl: string, hostname: string | null): string {
  if (hostname && hostname.trim().length > 0) return hostname.trim();
  try {
    return new URL(baseUrl).host || baseUrl;
  } catch {
    return baseUrl;
  }
}

export function ServerFileBrowserDialog({
  open,
  mode,
  api: explicitApi,
  title,
  confirmLabel,
  initialPath,
  defaultFileName,
  defaultExtension,
  acceptExtensions,
  allowBundleDirs = false,
  allowUpload,
  allowCreateFolder,
  showHidden: initialShowHidden = false,
  sessionId,
  onOpenChange,
  onConfirm,
  onRequestNativeSystemDialog,
}: ServerFileBrowserDialogProps) {
  const kernel = useKernel();
  const api = explicitApi ?? kernel.api;
  const runtimeCtx = useRuntimeContext();
  const canUseLocalDesktopFs = useCanUseLocalDesktopFs();
  const isRemote = useIsRemoteBackend();

  const normalizedMode = useMemo(() => normalizeBrowserMode(mode), [mode]);
  const effectiveExtensions = useMemo(
    () =>
      acceptExtensions && acceptExtensions.length > 0
        ? acceptExtensions
        : normalizedMode.defaultExtensions,
    [acceptExtensions, normalizedMode.defaultExtensions],
  );
  const effectiveDefaultExtension =
    defaultExtension !== undefined ? defaultExtension : normalizedMode.defaultExtension;
  const effectiveTitle = title ?? normalizedMode.defaultTitle;
  const effectiveConfirmLabel = confirmLabel ?? normalizedMode.defaultConfirmLabel;
  const showUploadButton =
    (allowUpload ?? normalizedMode.intent !== "select-dir") &&
    normalizedMode.intent !== "select-dir";
  const showCreateFolderButton = allowCreateFolder ?? true;
  const showSystemDialogButton =
    canUseLocalDesktopFs && typeof onRequestNativeSystemDialog === "function";

  const [includeHidden, setIncludeHidden] = useState(initialShowHidden);
  const [filterText, setFilterText] = useState("");
  const [sortKey, setSortKey] = useState<ServerEntrySortKey>("name");
  const [sortDirection, setSortDirection] = useState<SortDirection>("asc");
  const [selectedPath, setSelectedPath] = useState<string | null>(null);
  const [saveFileName, setSaveFileName] = useState(defaultFileName ?? "");
  const [editingPathBar, setEditingPathBar] = useState(false);
  const [pathBarDraft, setPathBarDraft] = useState("");
  const [creatingFolder, setCreatingFolder] = useState(false);
  const [newFolderName, setNewFolderName] = useState("");
  const [renamingEntry, setRenamingEntry] = useState<ServerFsEntryResource | null>(null);
  const [renameDraft, setRenameDraft] = useState("");
  const [pendingOverwrite, setPendingOverwrite] = useState<{
    readonly entry: ServerFsEntryResource;
    readonly fileName: string;
    readonly path: string;
  } | null>(null);
  const [pendingDelete, setPendingDelete] = useState<ServerFsEntryResource | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);
  const [submitting, setSubmitting] = useState(false);
  const [activeUpload, setActiveUpload] = useState<ActiveUploadState | null>(null);
  const [recentLocations, setRecentLocations] = useState<readonly RecentServerLocation[]>(
    () => loadRecentServerLocations(api.getBaseUrl()),
  );

  const uploadInputRef = useRef<HTMLInputElement | null>(null);
  const filterInputId = useId();
  const saveFileNameId = useId();
  const tableRegionId = useId();

  const directory = useServerDirectoryResource({
    api,
    filterExt:
      normalizedMode.intent === "open-file" || normalizedMode.intent === "save-file"
        ? effectiveExtensions
        : undefined,
    includeHidden,
    initialPath,
    open,
    preferSessionRoot: normalizedMode.preferSessionRoot,
    sessionId: sessionId ?? api.getActiveSessionId(),
  });

  // Reset transient inputs when the dialog opens or switches mode.
  const handleDialogOpenChange = useCallback(
    (nextOpen: boolean) => {
      if (!nextOpen) {
        activeUpload?.handle.abort();
        setActiveUpload(null);
        setCreatingFolder(false);
        setRenamingEntry(null);
        setPendingOverwrite(null);
        setPendingDelete(null);
        setActionError(null);
        setEditingPathBar(false);
      }
      onOpenChange(nextOpen);
    },
    [activeUpload, onOpenChange],
  );

  // Sync defaultFileName / recent locations when reopening for a new request.
  const prevOpenRef = useRef(open);
  const prevDefaultFileNameRef = useRef(defaultFileName);
  useEffect(() => {
    const justOpened = open && !prevOpenRef.current;
    const defaultChanged = open && defaultFileName !== prevDefaultFileNameRef.current;
    prevOpenRef.current = open;
    prevDefaultFileNameRef.current = defaultFileName;
    if (!justOpened && !defaultChanged) return;
    let cancelled = false;
    queueMicrotask(() => {
      if (cancelled) return;
      if (justOpened) {
        setFilterText("");
        setSelectedPath(null);
        setActionError(null);
        setCreatingFolder(false);
        setRenamingEntry(null);
        setPendingOverwrite(null);
        setPendingDelete(null);
        setEditingPathBar(false);
        setIncludeHidden(initialShowHidden);
        setRecentLocations(loadRecentServerLocations(api.getBaseUrl()));
      }
      setSaveFileName(defaultFileName ?? "");
    });
    return () => {
      cancelled = true;
    };
  }, [api, defaultFileName, initialShowHidden, open]);

  const visibleEntries = useMemo(
    () =>
      filterAndSortEntries(directory.entries, {
        allowBundleDirs,
        filterText,
        intent: normalizedMode.intent,
        sortDirection,
        sortKey,
      }),
    [
      allowBundleDirs,
      directory.entries,
      filterText,
      normalizedMode.intent,
      sortDirection,
      sortKey,
    ],
  );

  const selectedEntry = useMemo(
    () =>
      selectedPath
        ? visibleEntries.find((entry) => entry.path === selectedPath) ?? null
        : null,
    [selectedPath, visibleEntries],
  );

  const breadcrumbs = useMemo(
    () =>
      buildRootAnchoredBreadcrumbs(
        directory.currentPath,
        directory.roots,
        directory.rootId,
        runtimeCtx.pathSeparator,
      ),
    [
      directory.currentPath,
      directory.rootId,
      directory.roots,
      runtimeCtx.pathSeparator,
    ],
  );

  const saveValidation = useMemo(
    () =>
      normalizedMode.intent === "save-file"
        ? resolveSaveFileName(saveFileName, effectiveDefaultExtension)
        : { error: null, fileName: "" },
    [effectiveDefaultExtension, normalizedMode.intent, saveFileName],
  );

  const isEntrySelectableForConfirm = useCallback(
    (entry: ServerFsEntryResource | null): boolean => {
      if (!entry) return false;
      if (normalizedMode.intent === "select-dir") {
        return entry.kind === "dir" || isBundleDirectoryKind(entry.kind);
      }
      if (normalizedMode.intent === "open-file") {
        if (entry.kind === "dir") return false;
        if (isBundleDirectoryKind(entry.kind) && !allowBundleDirs) return false;
        return matchesAcceptedExtensions(entry.name, effectiveExtensions);
      }
      return true;
    },
    [allowBundleDirs, effectiveExtensions, normalizedMode.intent],
  );

  const recordVisitedFolder = useCallback(
    (path: string, label?: string) => {
      if (!path) return;
      const updated = recordRecentServerLocation(api.getBaseUrl(), path, label);
      setRecentLocations(updated);
    },
    [api],
  );

  const navigateDirectory = useCallback(
    (path: string, label?: string) => {
      setSelectedPath(null);
      setActionError(null);
      setEditingPathBar(false);
      setCreatingFolder(false);
      setRenamingEntry(null);
      directory.navigateTo(path);
      recordVisitedFolder(path, label);
    },
    [directory, recordVisitedFolder],
  );

  const submitSelection = useCallback(
    async (selection: ServerFileBrowserDialogSelection) => {
      setSubmitting(true);
      setActionError(null);
      try {
        if (directory.currentPath) {
          recordVisitedFolder(directory.currentPath);
        }
        await onConfirm?.(selection);
        handleDialogOpenChange(false);
      } catch (err) {
        setActionError(
          err instanceof Error && err.message
            ? err.message
            : "Operation failed.",
        );
      } finally {
        setSubmitting(false);
      }
    },
    [directory.currentPath, handleDialogOpenChange, onConfirm, recordVisitedFolder],
  );

  const handlePrimaryConfirm = useCallback(async () => {
    if (submitting) return;

    if (normalizedMode.intent === "browse") {
      if (selectedEntry && onConfirm) {
        await submitSelection({
          entry: selectedEntry,
          kind: selectedEntry.kind,
          name: selectedEntry.name,
          path: selectedEntry.path,
        });
      } else {
        handleDialogOpenChange(false);
      }
      return;
    }

    if (normalizedMode.intent === "select-dir") {
      const targetPath =
        selectedEntry &&
        (selectedEntry.kind === "dir" || isBundleDirectoryKind(selectedEntry.kind))
          ? selectedEntry.path
          : directory.currentPath;
      if (!targetPath) return;
      const targetName =
        selectedEntry?.name ??
        breadcrumbs[breadcrumbs.length - 1]?.label ??
        targetPath;
      await submitSelection({
        entry: selectedEntry ?? undefined,
        kind: selectedEntry?.kind ?? "dir",
        name: targetName,
        path: targetPath,
      });
      return;
    }

    if (normalizedMode.intent === "open-file") {
      if (!selectedEntry || !isEntrySelectableForConfirm(selectedEntry)) return;
      await submitSelection({
        entry: selectedEntry,
        kind: selectedEntry.kind,
        name: selectedEntry.name,
        path: selectedEntry.path,
      });
      return;
    }

    // save-file / save-project
    if (!directory.currentPath) return;
    if (saveValidation.error) {
      setActionError(saveValidation.error);
      return;
    }
    const targetFileName = saveValidation.fileName;
    const targetPath = joinServerPath(
      directory.currentPath,
      targetFileName,
      runtimeCtx.pathSeparator,
    );
    const collision = directory.entries.find(
      (entry) => entry.name.toLowerCase() === targetFileName.toLowerCase(),
    );
    if (collision) {
      if (collision.kind === "dir") {
        setActionError(`A folder named "${targetFileName}" already exists here.`);
        return;
      }
      setPendingOverwrite({
        entry: collision,
        fileName: targetFileName,
        path: targetPath,
      });
      return;
    }
    await submitSelection({
      kind: "new_file",
      name: targetFileName,
      overwrite: false,
      overwriteConfirmed: false,
      path: targetPath,
    });
  }, [
    breadcrumbs,
    directory.currentPath,
    directory.entries,
    handleDialogOpenChange,
    isEntrySelectableForConfirm,
    normalizedMode.intent,
    onConfirm,
    runtimeCtx.pathSeparator,
    saveValidation,
    selectedEntry,
    submitSelection,
    submitting,
  ]);

  const handleConfirmOverwrite = useCallback(async () => {
    if (!pendingOverwrite) return;
    const target = pendingOverwrite;
    setPendingOverwrite(null);
    await submitSelection({
      entry: target.entry,
      kind: target.entry.kind,
      name: target.fileName,
      overwrite: true,
      overwriteConfirmed: true,
      path: target.path,
    });
  }, [pendingOverwrite, submitSelection]);

  const handleActivateEntry = useCallback(
    (entry: ServerFsEntryResource) => {
      if (isNavigableDirectoryEntry(entry, allowBundleDirs)) {
        navigateDirectory(entry.path, entry.name);
        return;
      }
      setSelectedPath(entry.path);
      if (normalizedMode.intent === "save-file") {
        setSaveFileName(entry.name);
        return;
      }
      if (normalizedMode.intent === "open-file" && isEntrySelectableForConfirm(entry)) {
        void submitSelection({
          entry,
          kind: entry.kind,
          name: entry.name,
          path: entry.path,
        });
      }
    },
    [
      allowBundleDirs,
      isEntrySelectableForConfirm,
      navigateDirectory,
      normalizedMode.intent,
      submitSelection,
    ],
  );

  const handleRowSelect = useCallback(
    (entry: ServerFsEntryResource) => {
      setSelectedPath(entry.path);
      setActionError(null);
      if (
        normalizedMode.intent === "save-file" &&
        !isNavigableDirectoryEntry(entry, allowBundleDirs)
      ) {
        setSaveFileName(entry.name);
      }
    },
    [allowBundleDirs, normalizedMode.intent],
  );

  const handleTableKeyDown = useCallback(
    (event: KeyboardEvent<HTMLDivElement>) => {
      if (creatingFolder || renamingEntry || editingPathBar) return;

      if (event.key === "Backspace") {
        if (directory.parentPath) {
          event.preventDefault();
          setSelectedPath(null);
          directory.goUp();
        }
        return;
      }
      if (visibleEntries.length === 0) return;

      const currentIndex = selectedPath
        ? visibleEntries.findIndex((entry) => entry.path === selectedPath)
        : -1;

      if (event.key === "ArrowDown") {
        event.preventDefault();
        const nextIndex =
          currentIndex < 0 ? 0 : Math.min(visibleEntries.length - 1, currentIndex + 1);
        const next = visibleEntries[nextIndex];
        if (next) handleRowSelect(next);
        return;
      }

      if (event.key === "ArrowUp") {
        event.preventDefault();
        const nextIndex =
          currentIndex <= 0 ? 0 : currentIndex - 1;
        const next = visibleEntries[nextIndex];
        if (next) handleRowSelect(next);
        return;
      }

      if (event.key === "Enter" && selectedEntry) {
        event.preventDefault();
        handleActivateEntry(selectedEntry);
      }
    },
    [
      creatingFolder,
      directory,
      editingPathBar,
      handleActivateEntry,
      handleRowSelect,
      renamingEntry,
      selectedEntry,
      selectedPath,
      visibleEntries,
    ],
  );

  const handleSortToggle = useCallback(
    (key: ServerEntrySortKey) => {
      if (sortKey === key) {
        setSortDirection((dir) => (dir === "asc" ? "desc" : "asc"));
      } else {
        setSortKey(key);
        setSortDirection("asc");
      }
    },
    [sortKey],
  );

  const handleCreateFolderSubmit = useCallback(
    async (event: FormEvent) => {
      event.preventDefault();
      if (!directory.currentPath) return;
      const validationError = validateSingleSegmentName(newFolderName);
      if (validationError) {
        setActionError(validationError);
        return;
      }
      setSubmitting(true);
      setActionError(null);
      try {
        const created = await api.fs.mkdir({
          name: newFolderName.trim(),
          parent_path: directory.currentPath,
        });
        setCreatingFolder(false);
        setNewFolderName("");
        setSelectedPath(created.path);
        directory.refresh();
        toast.success("Folder created", created.name);
      } catch (err) {
        setActionError(
          err instanceof Error ? err.message : "Failed to create folder.",
        );
      } finally {
        setSubmitting(false);
      }
    },
    [api.fs, directory, newFolderName],
  );

  const handleRenameSubmit = useCallback(
    async (event: FormEvent) => {
      event.preventDefault();
      if (!renamingEntry) return;
      const validationError = validateSingleSegmentName(renameDraft);
      if (validationError) {
        setActionError(validationError);
        return;
      }
      setSubmitting(true);
      setActionError(null);
      try {
        const renamed = await api.fs.rename({
          new_name: renameDraft.trim(),
          path: renamingEntry.path,
        });
        setRenamingEntry(null);
        setRenameDraft("");
        setSelectedPath(renamed.path);
        directory.refresh();
        toast.success("Renamed", `${renamingEntry.name} → ${renamed.name}`);
      } catch (err) {
        setActionError(
          err instanceof Error ? err.message : "Failed to rename entry.",
        );
      } finally {
        setSubmitting(false);
      }
    },
    [api.fs, directory, renameDraft, renamingEntry],
  );

  const handleConfirmDelete = useCallback(async () => {
    if (!pendingDelete) return;
    const target = pendingDelete;
    setPendingDelete(null);
    setSubmitting(true);
    setActionError(null);
    try {
      await api.fs.deleteEntry({
        path: target.path,
        recursive: target.kind === "dir" || isBundleDirectoryKind(target.kind),
      });
      if (selectedPath === target.path) {
        setSelectedPath(null);
      }
      directory.refresh();
      toast.info("Deleted from server", target.name);
    } catch (err) {
      setActionError(
        err instanceof Error ? err.message : "Failed to delete entry.",
      );
    } finally {
      setSubmitting(false);
    }
  }, [api.fs, directory, pendingDelete, selectedPath]);

  const handleUploadFiles = useCallback(
    async (event: ChangeEvent<HTMLInputElement>) => {
      const files = Array.from(event.target.files ?? []);
      event.target.value = "";
      if (files.length === 0 || !directory.currentPath) return;

      const oversized = files.find(
        (file) => file.size > runtimeCtx.maxUploadBytes,
      );
      if (oversized) {
        setActionError(
          `"${oversized.name}" (${formatByteSize(oversized.size)}) exceeds the server upload limit of ${formatByteSize(runtimeCtx.maxUploadBytes)}.`,
        );
        return;
      }

      setActionError(null);
      const displayName =
        files.length === 1 ? files[0]!.name : `${files.length} files`;
      const handle = api.fs.upload(files, {
        conflictPolicy: "auto_rename",
        onProgress: (progress) => {
          setActiveUpload((prev) =>
            prev
              ? {
                  ...prev,
                  fraction: progress.fraction,
                  loaded: progress.loaded,
                  total: progress.total,
                }
              : prev,
          );
        },
        targetDir: directory.currentPath,
      });

      setActiveUpload({
        fileName: displayName,
        fraction: 0,
        handle,
        loaded: 0,
        total: files.reduce((acc, f) => acc + f.size, 0),
      });

      try {
        const result = await handle.promise;
        setActiveUpload(null);
        directory.refresh();
        const firstUploaded = result.uploaded[0];
        if (firstUploaded) {
          setSelectedPath(firstUploaded.path);
        }
        toast.success(
          "Upload complete",
          result.uploaded.length === 1
            ? `Uploaded ${result.uploaded[0]?.name ?? displayName}`
            : `Uploaded ${result.uploaded.length} files`,
        );
      } catch (err) {
        setActiveUpload(null);
        if (
          (err instanceof DOMException && err.name === "AbortError") ||
          (err instanceof Error && err.name === "AbortError")
        ) {
          toast.info("Upload cancelled", displayName);
          return;
        }
        setActionError(
          err instanceof Error ? err.message : "Upload to server failed.",
        );
      }
    },
    [api.fs, directory, runtimeCtx.maxUploadBytes],
  );

  const handleDownloadSelected = useCallback(
    async (entry: ServerFsEntryResource) => {
      if (entry.kind === "dir") return;
      setActionError(null);
      try {
        const downloaded = await api.fs.downloadToDevice(entry.path, {
          fallbackFileName: entry.name,
        });
        toast.success("Download started", downloaded.fileName);
      } catch (err) {
        setActionError(
          err instanceof Error ? err.message : "Failed to download file.",
        );
      }
    },
    [api.fs],
  );

  const handlePathBarSubmit = useCallback(
    (event: FormEvent) => {
      event.preventDefault();
      const trimmed = pathBarDraft.trim();
      if (!trimmed) return;
      navigateDirectory(trimmed);
    },
    [navigateDirectory, pathBarDraft],
  );

  const primaryDisabled = useMemo(() => {
    if (submitting || directory.loadingRoots || directory.loadingEntries) {
      return true;
    }
    if (normalizedMode.intent === "open-file") {
      return !isEntrySelectableForConfirm(selectedEntry);
    }
    if (normalizedMode.intent === "save-file") {
      return !directory.currentPath || saveValidation.error !== null;
    }
    if (normalizedMode.intent === "select-dir") {
      return !directory.currentPath;
    }
    return false;
  }, [
    directory.currentPath,
    directory.loadingEntries,
    directory.loadingRoots,
    isEntrySelectableForConfirm,
    normalizedMode.intent,
    saveValidation.error,
    selectedEntry,
    submitting,
  ]);

  const scopeBadgeLabel = isRemote
    ? `REMOTE · ${formatHostLabel(api.getBaseUrl(), runtimeCtx.hostname)}`
    : "LOCAL · Data Root";

  const canDownloadSelected =
    selectedEntry !== null &&
    selectedEntry.kind !== "dir" &&
    !isBundleDirectoryKind(selectedEntry.kind);

  const showRowManagerActions = normalizedMode.intent === "browse";
  const normalizedCurrent = normalizeComparablePath(directory.currentPath);

  return (
    <>
      <Dialog open={open} onOpenChange={handleDialogOpenChange}>
        <DialogContent
          className="fm-file-browser"
          data-mode={mode}
          data-slot="server-file-browser-dialog"
        >
          <DialogHeader className="fm-file-browser__header">
            <div className="fm-file-browser__header-row">
              <div className="fm-file-browser__header-title-group">
                <DialogTitle>{effectiveTitle}</DialogTitle>
                <Badge
                  className="fm-file-browser__scope-badge"
                  data-scope={isRemote ? "remote" : "local"}
                  variant={isRemote ? "accent" : "secondary"}
                >
                  <Server size={11} aria-hidden="true" />
                  <span>{scopeBadgeLabel}</span>
                </Badge>
              </div>
              <Button
                aria-label="Close server file browser"
                onClick={() => handleDialogOpenChange(false)}
                size="icon"
                type="button"
                variant="ghost"
              >
                <X size={15} aria-hidden="true" />
              </Button>
            </div>
            <DialogDescription className="fm-file-browser__description">
              {directory.browseRootLocked
                ? "Browsing within the server's authorized data roots."
                : "Browsing server filesystem."}
              {effectiveExtensions.length > 0
                ? ` Filter: ${effectiveExtensions.join(", ")}`
                : ""}
            </DialogDescription>
          </DialogHeader>

          {/* Navigation & filter toolbar */}
          <div className="fm-file-browser__toolbar">
            <div className="fm-file-browser__nav-buttons" role="group" aria-label="Directory controls">
              <Button
                aria-label="Go to parent directory"
                disabled={!directory.parentPath || directory.loadingEntries}
                disabledReason={
                  !directory.parentPath
                    ? "Already at the top authorized root directory."
                    : undefined
                }
                onClick={() => {
                  setSelectedPath(null);
                  directory.goUp();
                }}
                size="icon"
                title="Up (Backspace)"
                type="button"
                variant="ghost"
              >
                <ArrowUp size={14} aria-hidden="true" />
              </Button>
              <Button
                aria-label="Refresh directory"
                disabled={directory.loadingEntries}
                onClick={() => directory.refresh()}
                size="icon"
                title="Refresh"
                type="button"
                variant="ghost"
              >
                <RefreshCw
                  size={14}
                  aria-hidden="true"
                  className={directory.loadingEntries ? "fm-file-browser__spin" : undefined}
                />
              </Button>
              {showCreateFolderButton ? (
                <Button
                  aria-label="New folder"
                  disabled={!directory.currentPath || submitting}
                  onClick={() => {
                    setCreatingFolder((prev) => !prev);
                    setRenamingEntry(null);
                    setNewFolderName("");
                    setActionError(null);
                  }}
                  size="sm"
                  type="button"
                  variant="ghost"
                >
                  <FolderPlus size={14} aria-hidden="true" />
                  <span>New folder</span>
                </Button>
              ) : null}
            </div>

            {/* Breadcrumbs / editable mono path bar */}
            {editingPathBar ? (
              <form
                className="fm-file-browser__path-form"
                onSubmit={handlePathBarSubmit}
              >
                <Input
                  aria-label="Server directory path"
                  autoFocus
                  className="fm-file-browser__path-input"
                  onChange={(event) => setPathBarDraft(event.target.value)}
                  onKeyDown={(event) => {
                    if (event.key === "Escape") {
                      event.stopPropagation();
                      setEditingPathBar(false);
                    }
                  }}
                  value={pathBarDraft}
                />
                <Button size="sm" type="submit" variant="secondary">
                  Go
                </Button>
                <Button
                  onClick={() => setEditingPathBar(false)}
                  size="sm"
                  type="button"
                  variant="ghost"
                >
                  Cancel
                </Button>
              </form>
            ) : (
              <div className="fm-file-browser__breadcrumb-wrap">
                <nav
                  aria-label="Current server folder"
                  className="fm-file-browser__breadcrumbs"
                >
                  {breadcrumbs.map((segment, index) => (
                    <span
                      className="fm-file-browser__breadcrumb-item"
                      key={segment.path}
                    >
                      {index > 0 ? (
                        <ChevronRight
                          size={12}
                          aria-hidden="true"
                          className="fm-file-browser__breadcrumb-sep"
                        />
                      ) : null}
                      <button
                        aria-current={segment.isCurrent ? "location" : undefined}
                        className="fm-file-browser__breadcrumb-btn"
                        data-current={segment.isCurrent ? "true" : undefined}
                        disabled={segment.isCurrent}
                        onClick={() => navigateDirectory(segment.path, segment.label)}
                        title={segment.path}
                        type="button"
                      >
                        {segment.label}
                      </button>
                    </span>
                  ))}
                </nav>
                <button
                  aria-label="Edit server path"
                  className="fm-file-browser__edit-path-btn"
                  onClick={() => {
                    setPathBarDraft(directory.currentPath);
                    setEditingPathBar(true);
                  }}
                  title={directory.currentPath || "Edit path"}
                  type="button"
                >
                  <Pencil size={12} aria-hidden="true" />
                </button>
              </div>
            )}

            <div className="fm-file-browser__filter-group">
              <label className="fm-file-browser__search" htmlFor={filterInputId}>
                <Search size={13} aria-hidden="true" />
                <input
                  aria-label="Filter files in folder"
                  className="fm-file-browser__search-input"
                  id={filterInputId}
                  onChange={(event) => setFilterText(event.target.value)}
                  placeholder="Filter…"
                  type="search"
                  value={filterText}
                />
              </label>
              <label className="fm-file-browser__hidden-toggle">
                <input
                  checked={includeHidden}
                  onChange={(event) => setIncludeHidden(event.target.checked)}
                  type="checkbox"
                />
                <span>Hidden</span>
              </label>
            </div>
          </div>

          {/* Inline new-folder or rename bar */}
          {creatingFolder ? (
            <form
              className="fm-file-browser__inline-form"
              onSubmit={(event) => void handleCreateFolderSubmit(event)}
            >
              <FolderPlus size={14} aria-hidden="true" />
              <Input
                aria-label="New folder name"
                autoFocus
                className="fm-file-browser__inline-input"
                onChange={(event) => setNewFolderName(event.target.value)}
                placeholder="New folder name"
                value={newFolderName}
              />
              <Button disabled={submitting} size="sm" type="submit" variant="primary">
                Create
              </Button>
              <Button
                onClick={() => setCreatingFolder(false)}
                size="sm"
                type="button"
                variant="ghost"
              >
                Cancel
              </Button>
            </form>
          ) : null}

          {renamingEntry ? (
            <form
              className="fm-file-browser__inline-form"
              onSubmit={(event) => void handleRenameSubmit(event)}
            >
              <Pencil size={14} aria-hidden="true" />
              <Input
                aria-label="New name"
                autoFocus
                className="fm-file-browser__inline-input"
                onChange={(event) => setRenameDraft(event.target.value)}
                value={renameDraft}
              />
              <Button disabled={submitting} size="sm" type="submit" variant="primary">
                Rename
              </Button>
              <Button
                onClick={() => setRenamingEntry(null)}
                size="sm"
                type="button"
                variant="ghost"
              >
                Cancel
              </Button>
            </form>
          ) : null}

          {/* Active multipart upload bar */}
          {activeUpload ? (
            <div className="fm-file-browser__upload-bar" role="status" aria-live="polite">
              <div className="fm-file-browser__upload-meta">
                <span className="fm-file-browser__upload-name">
                  Uploading {activeUpload.fileName}
                </span>
                <span className="fm-file-browser__mono-num">
                  {formatByteSize(activeUpload.loaded)}
                  {activeUpload.total ? ` / ${formatByteSize(activeUpload.total)}` : ""}
                </span>
              </div>
              <Progress
                value={
                  activeUpload.fraction !== null
                    ? Math.round(activeUpload.fraction * 100)
                    : undefined
                }
              />
              <Button
                onClick={() => activeUpload.handle.abort()}
                size="sm"
                type="button"
                variant="ghost"
              >
                Cancel
              </Button>
            </div>
          ) : null}

          {actionError || directory.error ? (
            <div className="fm-file-browser__error" role="alert">
              {actionError ?? directory.error}
            </div>
          ) : null}

          {/* Two-column body: shortcuts sidebar + directory table */}
          <div className="fm-file-browser__body">
            <aside
              aria-label="Server locations"
              className="fm-file-browser__sidebar"
            >
              <div className="fm-file-browser__sidebar-section">
                <div className="fm-file-browser__sidebar-heading">Locations</div>
                <ul className="fm-file-browser__shortcut-list">
                  {directory.roots.map((root) => {
                    const active =
                      normalizeComparablePath(root.path) === normalizedCurrent;
                    return (
                      <li key={root.id}>
                        <button
                          className="fm-file-browser__shortcut-btn"
                          data-active={active ? "true" : undefined}
                          data-root-kind={root.kind}
                          onClick={() => navigateDirectory(root.path, root.label)}
                          title={root.path}
                          type="button"
                        >
                          {rootShortcutIcon(root.kind)}
                          <span className="fm-file-browser__shortcut-label">
                            {root.label}
                          </span>
                        </button>
                      </li>
                    );
                  })}
                </ul>
              </div>

              {recentLocations.length > 0 ? (
                <div className="fm-file-browser__sidebar-section">
                  <div className="fm-file-browser__sidebar-heading">Recent</div>
                  <ul className="fm-file-browser__shortcut-list">
                    {recentLocations.map((recent) => {
                      const active =
                        normalizeComparablePath(recent.path) === normalizedCurrent;
                      return (
                        <li key={recent.path}>
                          <button
                            className="fm-file-browser__shortcut-btn"
                            data-active={active ? "true" : undefined}
                            onClick={() => navigateDirectory(recent.path, recent.label)}
                            title={recent.path}
                            type="button"
                          >
                            <History size={13} aria-hidden="true" />
                            <span className="fm-file-browser__shortcut-label">
                              {recent.label}
                            </span>
                          </button>
                        </li>
                      );
                    })}
                  </ul>
                </div>
              ) : null}
            </aside>

            <div
              aria-label="Server directory contents"
              className="fm-file-browser__table-wrap"
              id={tableRegionId}
              onKeyDown={handleTableKeyDown}
              role="region"
              tabIndex={0}
            >
              {directory.loadingRoots || (directory.loadingEntries && visibleEntries.length === 0) ? (
                <div className="fm-file-browser__loading">Loading folder…</div>
              ) : visibleEntries.length === 0 ? (
                <EmptyState
                  description={
                    filterText.trim().length > 0
                      ? "No entries match your filter."
                      : "This server directory is empty."
                  }
                  heading={
                    filterText.trim().length > 0
                      ? "No matching files"
                      : "Empty folder"
                  }
                  icon={<FolderOpen size={22} aria-hidden="true" />}
                  size="compact"
                />
              ) : (
                <table className="fm-file-browser__table">
                  <thead>
                    <tr>
                      <th scope="col" className="fm-file-browser__col-name">
                        <button
                          className="fm-file-browser__sort-btn"
                          onClick={() => handleSortToggle("name")}
                          type="button"
                        >
                          <span>Name</span>
                          <ArrowUpDown size={11} aria-hidden="true" />
                        </button>
                      </th>
                      <th scope="col" className="fm-file-browser__col-kind">
                        <button
                          className="fm-file-browser__sort-btn"
                          onClick={() => handleSortToggle("kind")}
                          type="button"
                        >
                          <span>Type</span>
                        </button>
                      </th>
                      <th scope="col" className="fm-file-browser__col-size">
                        <button
                          className="fm-file-browser__sort-btn"
                          onClick={() => handleSortToggle("size")}
                          type="button"
                        >
                          <span>Size</span>
                        </button>
                      </th>
                      <th scope="col" className="fm-file-browser__col-modified">
                        <button
                          className="fm-file-browser__sort-btn"
                          onClick={() => handleSortToggle("modified")}
                          type="button"
                        >
                          <span>Modified</span>
                        </button>
                      </th>
                      {showRowManagerActions ? (
                        <th scope="col" className="fm-file-browser__col-actions">
                          <span className="sr-only">Actions</span>
                        </th>
                      ) : null}
                    </tr>
                  </thead>
                  <tbody>
                    {visibleEntries.map((entry) => {
                      const isSelected = selectedPath === entry.path;
                      const { stem, extension } = splitFileNameForDisplay(entry.name);
                      return (
                        <tr
                          aria-selected={isSelected}
                          className="fm-file-browser__row"
                          data-entry-kind={entry.kind}
                          data-selected={isSelected ? "true" : undefined}
                          key={entry.path}
                          onClick={() => handleRowSelect(entry)}
                          onDoubleClick={() => handleActivateEntry(entry)}
                          onKeyDown={(event) => {
                            if (event.key === "Enter") {
                              event.preventDefault();
                              handleActivateEntry(entry);
                            } else if (event.key === " ") {
                              event.preventDefault();
                              handleRowSelect(entry);
                            }
                          }}
                        >
                          <td className="fm-file-browser__cell-name" title={entry.path}>
                            <div className="fm-file-browser__name-inner">
                              {entryIcon(entry.kind)}
                              <span className="fm-file-browser__filename">
                                <span className="fm-file-browser__filename-stem">
                                  {stem}
                                </span>
                                {extension ? (
                                  <span className="fm-file-browser__filename-ext">
                                    {extension}
                                  </span>
                                ) : null}
                              </span>
                            </div>
                          </td>
                          <td className="fm-file-browser__cell-kind">
                            <Badge variant="secondary">{entryKindLabel(entry.kind)}</Badge>
                          </td>
                          <td className="fm-file-browser__cell-size fm-file-browser__mono-num">
                            {entry.kind === "dir" ? "—" : formatByteSize(entry.size_bytes)}
                          </td>
                          <td className="fm-file-browser__cell-modified fm-file-browser__mono-num">
                            {formatModifiedTime(entry.modified_unix_ms)}
                          </td>
                          {showRowManagerActions ? (
                            <td
                              className="fm-file-browser__cell-actions"
                              onClick={(event) => event.stopPropagation()}
                            >
                              {entry.kind !== "dir" && !isBundleDirectoryKind(entry.kind) ? (
                                <Button
                                  aria-label={`Download ${entry.name}`}
                                  onClick={() => void handleDownloadSelected(entry)}
                                  size="icon"
                                  title="Download"
                                  type="button"
                                  variant="ghost"
                                >
                                  <Download size={13} aria-hidden="true" />
                                </Button>
                              ) : null}
                              {entry.writable ? (
                                <>
                                  <Button
                                    aria-label={`Rename ${entry.name}`}
                                    onClick={() => {
                                      setRenamingEntry(entry);
                                      setRenameDraft(entry.name);
                                      setCreatingFolder(false);
                                      setActionError(null);
                                    }}
                                    size="icon"
                                    title="Rename"
                                    type="button"
                                    variant="ghost"
                                  >
                                    <Pencil size={13} aria-hidden="true" />
                                  </Button>
                                  <Button
                                    aria-label={`Delete ${entry.name}`}
                                    onClick={() => setPendingDelete(entry)}
                                    size="icon"
                                    title="Delete"
                                    type="button"
                                    variant="ghost"
                                  >
                                    <Trash2 size={13} aria-hidden="true" />
                                  </Button>
                                </>
                              ) : null}
                            </td>
                          ) : null}
                        </tr>
                      );
                    })}
                  </tbody>
                </table>
              )}
              {directory.truncated ? (
                <div className="fm-file-browser__truncated-note">
                  Directory listing truncated — refine with the filter box or navigate into a subfolder.
                </div>
              ) : null}
            </div>
          </div>

          {/* Save-file filename bar */}
          {normalizedMode.intent === "save-file" ? (
            <div className="fm-file-browser__save-bar">
              <label
                className="fm-file-browser__save-label"
                htmlFor={saveFileNameId}
              >
                File name
              </label>
              <Input
                className="fm-file-browser__save-input"
                id={saveFileNameId}
                onChange={(event) => {
                  setSaveFileName(event.target.value);
                  setActionError(null);
                }}
                onKeyDown={(event) => {
                  if (event.key === "Enter" && !primaryDisabled) {
                    event.preventDefault();
                    void handlePrimaryConfirm();
                  }
                }}
                placeholder={
                  effectiveDefaultExtension
                    ? `project${effectiveDefaultExtension}`
                    : "filename"
                }
                value={saveFileName}
              />
              {saveValidation.error && saveFileName.trim().length > 0 ? (
                <span className="fm-file-browser__save-error" role="alert">
                  {saveValidation.error}
                </span>
              ) : !saveValidation.error &&
                saveFileName.trim().length > 0 &&
                saveValidation.fileName !== saveFileName.trim() ? (
                <span className="fm-file-browser__save-hint">
                  Saves as <code>{saveValidation.fileName}</code>
                </span>
              ) : null}
            </div>
          ) : null}

          <DialogFooter className="fm-file-browser__footer">
            <div className="fm-file-browser__footer-left">
              {showUploadButton ? (
                <>
                  <input
                    aria-hidden="true"
                    className="sr-only"
                    multiple
                    onChange={(event) => void handleUploadFiles(event)}
                    ref={uploadInputRef}
                    tabIndex={-1}
                    type="file"
                  />
                  <Button
                    disabled={!directory.currentPath || Boolean(activeUpload)}
                    onClick={() => uploadInputRef.current?.click()}
                    size="sm"
                    type="button"
                    variant="secondary"
                  >
                    <Upload size={13} aria-hidden="true" />
                    <span>Upload from computer…</span>
                  </Button>
                </>
              ) : null}
              {canDownloadSelected && selectedEntry ? (
                <Button
                  onClick={() => void handleDownloadSelected(selectedEntry)}
                  size="sm"
                  type="button"
                  variant="ghost"
                >
                  <Download size={13} aria-hidden="true" />
                  <span>Download</span>
                </Button>
              ) : null}
              {showSystemDialogButton ? (
                <Button
                  data-slot="system-dialog-fallback-btn"
                  onClick={() => {
                    handleDialogOpenChange(false);
                    onRequestNativeSystemDialog?.();
                  }}
                  size="sm"
                  type="button"
                  variant="ghost"
                >
                  <span>System dialog…</span>
                </Button>
              ) : null}
            </div>

            <div className="fm-file-browser__footer-right">
              <Button
                onClick={() => handleDialogOpenChange(false)}
                size="sm"
                type="button"
                variant="ghost"
              >
                Cancel
              </Button>
              <Button
                data-slot="server-browser-confirm-btn"
                disabled={primaryDisabled}
                onClick={() => void handlePrimaryConfirm()}
                size="sm"
                type="button"
                variant="primary"
              >
                {submitting ? "Working…" : effectiveConfirmLabel}
              </Button>
            </div>
          </DialogFooter>
        </DialogContent>
      </Dialog>

      {/* Overwrite confirmation AlertDialog */}
      <AlertDialog
        open={pendingOverwrite !== null}
        onOpenChange={(nextOpen) => {
          if (!nextOpen) setPendingOverwrite(null);
        }}
      >
        <AlertDialogContent data-slot="server-browser-overwrite-alert">
          <AlertDialogHeader>
            <AlertDialogTitle>Overwrite existing file?</AlertDialogTitle>
            <AlertDialogDescription>
              <code>{pendingOverwrite?.fileName}</code> already exists in this server
              folder. Overwriting replaces its current contents.
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel autoFocus>Cancel</AlertDialogCancel>
            <AlertDialogAction
              onClick={() => void handleConfirmOverwrite()}
              variant="danger"
            >
              Overwrite
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>

      {/* Delete confirmation AlertDialog */}
      <AlertDialog
        open={pendingDelete !== null}
        onOpenChange={(nextOpen) => {
          if (!nextOpen) setPendingDelete(null);
        }}
      >
        <AlertDialogContent data-slot="server-browser-delete-alert">
          <AlertDialogHeader>
            <AlertDialogTitle>Delete from server?</AlertDialogTitle>
            <AlertDialogDescription>
              Permanently delete <code>{pendingDelete?.name}</code>
              {pendingDelete?.kind === "dir" ||
              (pendingDelete && isBundleDirectoryKind(pendingDelete.kind))
                ? " and all of its contents"
                : ""}
              ? This cannot be undone.
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel autoFocus>Cancel</AlertDialogCancel>
            <AlertDialogAction
              onClick={() => void handleConfirmDelete()}
              variant="danger"
            >
              Delete
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </>
  );
}
