"use client";

import {
  Box,
  ChevronRight,
  Copy,
  Database,
  Download,
  ExternalLink,
  File,
  FileArchive,
  FileCode2,
  FileSpreadsheet,
  Folder,
  FolderKanban,
  FolderOpen,
  FolderPlus,
  Pencil,
  Play,
  RefreshCw,
  Trash2,
  Upload,
  Waves,
} from "lucide-react";
import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type ChangeEvent,
  type DragEvent,
  type FormEvent,
} from "react";

import { SESSION_FILES_PATH } from "@/kernel/api/apiPaths";
import type {
  ServerFsEntryKind,
  SessionFileEntryResource,
  SessionFileUploadResponse,
  StreamingUploadHandle,
} from "@/kernel/api/apiTypes";
import { ControlRoomApiError } from "@/kernel/api/ControlRoomApi";
import { createCommandContext } from "@/kernel/commands/commandContext";
import { useRuntimeContext } from "@/kernel/runtime/useRuntimeContext";
import type { KernelApi } from "@/kernel/types";
import { focusOrOpenScriptEditor, getScriptEditorHostActions } from "@/modules/script-editor/public";
import {
  formatByteSize,
  splitFileNameForDisplay,
  validateSingleSegmentName,
} from "@/shared/files/ServerFileBrowserDialog.model";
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
import { Button } from "@/shared/ui/Button";
import { EmptyState } from "@/shared/ui/EmptyState";
import { Input } from "@/shared/ui/Input";
import { toast } from "@/shared/ui/toastStore";

import {
  buildSessionBreadcrumbs,
  joinSessionRelPath,
  resolveSessionFileWorkspaceAction,
  validateSessionUploadSize,
  type SessionUploadPolicyChoice,
  type SessionUploadQueueItem,
} from "./SessionFilesPanel.model";
import { SessionFilesUploadQueue } from "./SessionFilesUploadQueue";
import { useSessionFilesResource } from "./useSessionFilesResource";

function sessionEntryIcon(kind: ServerFsEntryKind) {
  switch (kind) {
    case "dir":
      return <Folder size={14} aria-hidden="true" className="fm-file-browser__icon--dir" />;
    case "run_dir":
      return <FolderKanban size={14} aria-hidden="true" className="fm-file-browser__icon--bundle" />;
    case "zarr":
      return <Database size={14} aria-hidden="true" className="fm-file-browser__icon--bundle" />;
    case "project":
      return <FileArchive size={14} aria-hidden="true" className="fm-file-browser__icon--project" />;
    case "script":
      return <FileCode2 size={14} aria-hidden="true" className="fm-file-browser__icon--script" />;
    case "mesh":
      return <Box size={14} aria-hidden="true" className="fm-file-browser__icon--mesh" />;
    case "field_state":
      return <Waves size={14} aria-hidden="true" className="fm-file-browser__icon--field" />;
    case "hdf5":
      return <Database size={14} aria-hidden="true" className="fm-file-browser__icon--data" />;
    case "csv":
      return <FileSpreadsheet size={14} aria-hidden="true" className="fm-file-browser__icon--data" />;
    case "file":
      return <File size={14} aria-hidden="true" className="fm-file-browser__icon--file" />;
  }
}

function isAbortError(error: unknown): boolean {
  return (
    (error instanceof DOMException && error.name === "AbortError") ||
    (error instanceof Error && error.name === "AbortError")
  );
}

function isFileExistsConflict(error: unknown): boolean {
  return (
    error instanceof ControlRoomApiError &&
    error.status === 409 &&
    (error.code === "file_exists" || error.code === "file_already_exists")
  );
}

let uploadIdCounter = 0;

export function SessionFilesPanel({ kernel }: { readonly kernel: KernelApi }) {
  const runtimeCtx = useRuntimeContext();
  const [currentRelPath, setCurrentRelPath] = useState("");
  const [conflictPolicy, setConflictPolicy] =
    useState<SessionUploadPolicyChoice>("fail");
  const [queueItems, setQueueItems] = useState<readonly SessionUploadQueueItem[]>([]);
  const [dragActive, setDragActive] = useState(false);
  const [creatingFolder, setCreatingFolder] = useState(false);
  const [newFolderName, setNewFolderName] = useState("");
  const [renamingEntry, setRenamingEntry] =
    useState<SessionFileEntryResource | null>(null);
  const [renameDraft, setRenameDraft] = useState("");
  const [pendingDelete, setPendingDelete] =
    useState<SessionFileEntryResource | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);
  const [mutating, setMutating] = useState(false);

  const fileInputRef = useRef<HTMLInputElement | null>(null);
  const dragDepthRef = useRef(0);
  const activeHandlesRef = useRef(
    new Map<string, StreamingUploadHandle<SessionFileUploadResponse>>(),
  );
  const batchPolicyOverrideRef = useRef<
    Exclude<SessionUploadPolicyChoice, "fail"> | "cancel" | null
  >(null);

  const { hasActiveSession, resource, sessionId, sessionScopeKey } =
    useSessionFilesResource(currentRelPath);

  // Abort any in-flight uploads on unmount or session switch.
  useEffect(() => {
    const handles = activeHandlesRef.current;
    return () => {
      for (const handle of handles.values()) {
        handle.abort();
      }
      handles.clear();
    };
  }, [sessionId]);

  const maxUploadBytes =
    resource.data?.max_upload_bytes ?? runtimeCtx.maxUploadBytes;

  const breadcrumbs = useMemo(
    () => buildSessionBreadcrumbs(currentRelPath),
    [currentRelPath],
  );

  const invalidateSessionFiles = useCallback(
    (revision?: number) => {
      kernel.resources.invalidatePrefix(
        SESSION_FILES_PATH,
        revision ?? Date.now(),
      );
      resource.refetch();
    },
    [kernel.resources, resource],
  );

  const updateQueueItem = useCallback(
    (
      id: string,
      updater: (item: SessionUploadQueueItem) => SessionUploadQueueItem,
    ) => {
      setQueueItems((previous) =>
        previous.map((item) => (item.id === id ? updater(item) : item)),
      );
    },
    [],
  );

  const startSingleUpload = useCallback(
    async (
      item: SessionUploadQueueItem,
      policy: SessionUploadPolicyChoice,
    ): Promise<void> => {
      const sizeError = validateSessionUploadSize(item.file, maxUploadBytes);
      if (sizeError) {
        updateQueueItem(item.id, (prev) => ({
          ...prev,
          error: sizeError,
          status: "error",
        }));
        return;
      }

      updateQueueItem(item.id, (prev) => ({
        ...prev,
        error: null,
        fraction: 0,
        loaded: 0,
        status: "uploading",
        total: item.file.size,
      }));

      const handle = kernel.api.sessionFiles.upload(item.file, {
        conflictPolicy: policy,
        onProgress: (progress) => {
          updateQueueItem(item.id, (prev) => ({
            ...prev,
            fraction: progress.fraction,
            loaded: progress.loaded,
            total: progress.total ?? prev.sizeBytes,
          }));
        },
        targetDir: item.targetDir || undefined,
      });
      activeHandlesRef.current.set(item.id, handle);

      try {
        const result = await handle.promise;
        activeHandlesRef.current.delete(item.id);
        const uploaded = result.uploaded[0];
        updateQueueItem(item.id, (prev) => ({
          ...prev,
          error: null,
          fraction: 1,
          loaded: prev.sizeBytes,
          savedRelativePath: uploaded?.relative_path ?? prev.fileName,
          status: "done",
        }));
        invalidateSessionFiles(result.session_files_revision);
        toast.success(
          "Uploaded to session",
          uploaded?.renamed_from
            ? `${uploaded.renamed_from} saved as ${uploaded.name}`
            : uploaded?.name ?? item.fileName,
        );
      } catch (err) {
        activeHandlesRef.current.delete(item.id);
        if (isAbortError(err)) {
          updateQueueItem(item.id, (prev) => ({
            ...prev,
            error: null,
            status: "cancelled",
          }));
          return;
        }
        if (isFileExistsConflict(err)) {
          const override = batchPolicyOverrideRef.current;
          if (override === "cancel") {
            updateQueueItem(item.id, (prev) => ({
              ...prev,
              error: null,
              status: "cancelled",
            }));
            return;
          }
          if (override === "overwrite" || override === "auto_rename") {
            await startSingleUpload(item, override);
            return;
          }
          updateQueueItem(item.id, (prev) => ({
            ...prev,
            error: err instanceof Error ? err.message : "File already exists.",
            status: "conflict",
          }));
          return;
        }
        updateQueueItem(item.id, (prev) => ({
          ...prev,
          error:
            err instanceof Error && err.message
              ? err.message
              : "Upload failed.",
          status: "error",
        }));
      }
    },
    [invalidateSessionFiles, kernel.api.sessionFiles, maxUploadBytes, updateQueueItem],
  );

  const enqueueFiles = useCallback(
    (files: readonly File[]) => {
      if (!hasActiveSession || files.length === 0) return;
      batchPolicyOverrideRef.current = null;
      setActionError(null);

      const newItems: SessionUploadQueueItem[] = files.map((file) => {
        uploadIdCounter += 1;
        return {
          error: null,
          file,
          fileName: file.name || `file-${uploadIdCounter}`,
          fraction: null,
          id: `session-upload-${uploadIdCounter}`,
          loaded: 0,
          savedRelativePath: null,
          sizeBytes: file.size,
          status: "queued",
          targetDir: currentRelPath,
          total: file.size,
        };
      });

      setQueueItems((prev) => [...newItems, ...prev]);

      for (const item of newItems) {
        void startSingleUpload(item, conflictPolicy);
      }
    },
    [conflictPolicy, currentRelPath, hasActiveSession, startSingleUpload],
  );

  const handleFileInputChange = useCallback(
    (event: ChangeEvent<HTMLInputElement>) => {
      const files = Array.from(event.target.files ?? []);
      event.target.value = "";
      enqueueFiles(files);
    },
    [enqueueFiles],
  );

  const handleDragEnter = useCallback(
    (event: DragEvent<HTMLElement>) => {
      if (!hasActiveSession) return;
      event.preventDefault();
      dragDepthRef.current += 1;
      setDragActive(true);
    },
    [hasActiveSession],
  );

  const handleDragOver = useCallback(
    (event: DragEvent<HTMLElement>) => {
      if (!hasActiveSession) return;
      event.preventDefault();
      if (event.dataTransfer) {
        event.dataTransfer.dropEffect = "copy";
      }
    },
    [hasActiveSession],
  );

  const handleDragLeave = useCallback(
    (event: DragEvent<HTMLElement>) => {
      if (!hasActiveSession) return;
      event.preventDefault();
      dragDepthRef.current = Math.max(0, dragDepthRef.current - 1);
      if (dragDepthRef.current === 0) {
        setDragActive(false);
      }
    },
    [hasActiveSession],
  );

  const handleDrop = useCallback(
    (event: DragEvent<HTMLElement>) => {
      if (!hasActiveSession) return;
      event.preventDefault();
      dragDepthRef.current = 0;
      setDragActive(false);
      const files = Array.from(event.dataTransfer?.files ?? []);
      enqueueFiles(files);
    },
    [enqueueFiles, hasActiveSession],
  );

  const handleCancelUpload = useCallback((id: string) => {
    const handle = activeHandlesRef.current.get(id);
    if (handle) {
      handle.abort();
      activeHandlesRef.current.delete(id);
    }
    setQueueItems((prev) =>
      prev.map((item) =>
        item.id === id ? { ...item, error: null, status: "cancelled" } : item,
      ),
    );
  }, []);

  const handleDismissUpload = useCallback((id: string) => {
    setQueueItems((prev) => prev.filter((item) => item.id !== id));
  }, []);

  const handleRetryUpload = useCallback(
    (id: string) => {
      const target = queueItems.find((item) => item.id === id);
      if (!target) return;
      void startSingleUpload(target, conflictPolicy);
    },
    [conflictPolicy, queueItems, startSingleUpload],
  );

  const handleResolveConflict = useCallback(
    (
      id: string,
      decision: Exclude<SessionUploadPolicyChoice, "fail"> | "cancel",
      applyToAll: boolean,
    ) => {
      if (applyToAll) {
        batchPolicyOverrideRef.current = decision;
      }
      const targets = applyToAll
        ? queueItems.filter((item) => item.status === "conflict")
        : queueItems.filter((item) => item.id === id);

      for (const target of targets) {
        if (decision === "cancel") {
          updateQueueItem(target.id, (prev) => ({
            ...prev,
            error: null,
            status: "cancelled",
          }));
        } else {
          void startSingleUpload(target, decision);
        }
      }
    },
    [queueItems, startSingleUpload, updateQueueItem],
  );

  const handleCreateFolderSubmit = useCallback(
    async (event: FormEvent) => {
      event.preventDefault();
      const validationError = validateSingleSegmentName(newFolderName);
      if (validationError) {
        setActionError(validationError);
        return;
      }
      setMutating(true);
      setActionError(null);
      try {
        const targetRel = joinSessionRelPath(currentRelPath, newFolderName.trim());
        await kernel.api.sessionFiles.mkdir(targetRel);
        setCreatingFolder(false);
        setNewFolderName("");
        invalidateSessionFiles();
        toast.success("Folder created", targetRel);
      } catch (err) {
        setActionError(
          err instanceof Error ? err.message : "Failed to create folder.",
        );
      } finally {
        setMutating(false);
      }
    },
    [currentRelPath, invalidateSessionFiles, kernel.api.sessionFiles, newFolderName],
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
      setMutating(true);
      setActionError(null);
      try {
        const parentRel = renamingEntry.relative_path.includes("/")
          ? renamingEntry.relative_path.slice(
              0,
              renamingEntry.relative_path.lastIndexOf("/"),
            )
          : "";
        const nextRel = joinSessionRelPath(parentRel, renameDraft.trim());
        await kernel.api.sessionFiles.rename(renamingEntry.relative_path, nextRel);
        setRenamingEntry(null);
        setRenameDraft("");
        invalidateSessionFiles();
        toast.success("Renamed", nextRel);
      } catch (err) {
        setActionError(
          err instanceof Error ? err.message : "Failed to rename entry.",
        );
      } finally {
        setMutating(false);
      }
    },
    [invalidateSessionFiles, kernel.api.sessionFiles, renameDraft, renamingEntry],
  );

  const handleConfirmDelete = useCallback(async () => {
    if (!pendingDelete) return;
    const target = pendingDelete;
    setPendingDelete(null);
    setMutating(true);
    setActionError(null);
    try {
      const deleted = await kernel.api.sessionFiles.deleteEntry(
        target.relative_path,
        target.kind === "dir",
      );
      invalidateSessionFiles(deleted.session_files_revision);
      toast.info("Deleted from session", target.relative_path);
    } catch (err) {
      setActionError(
        err instanceof Error ? err.message : "Failed to delete file.",
      );
    } finally {
      setMutating(false);
    }
  }, [invalidateSessionFiles, kernel.api.sessionFiles, pendingDelete]);

  const handleCopyPath = useCallback(async (entry: SessionFileEntryResource) => {
    try {
      if (typeof navigator !== "undefined" && navigator.clipboard?.writeText) {
        await navigator.clipboard.writeText(entry.relative_path);
      }
      toast.info("Copied session path", entry.relative_path);
    } catch {
      toast.info("Session relative path", entry.relative_path);
    }
  }, []);

  const handleDownload = useCallback(
    async (entry: SessionFileEntryResource) => {
      try {
        const result = await kernel.api.sessionFiles.downloadToDevice(
          entry.relative_path,
          { fallbackFileName: entry.name },
        );
        toast.success("Download started", result.fileName);
      } catch (err) {
        setActionError(
          err instanceof Error ? err.message : "Failed to download file.",
        );
      }
    },
    [kernel.api.sessionFiles],
  );

  const handleUseInWorkspace = useCallback(
    async (entry: SessionFileEntryResource) => {
      const action = resolveSessionFileWorkspaceAction(entry);
      if (!action) return;
      setActionError(null);
      try {
        if (action.kind === "import-stl") {
          const imported = await kernel.api.sessionFiles.importAsset({
            relative_path: entry.relative_path,
          });
          toast.success(
            "Geometry imported from session",
            `${imported.name} (${formatByteSize(imported.size_bytes)})`,
          );
          return;
        }
        if (action.kind === "bind-script") {
          if (!sessionId || !sessionScopeKey || resource.data?.session_id !== sessionId) {
            setActionError("Refresh the session files before binding a script.");
            return;
          }
          const bind = getScriptEditorHostActions().bindSessionScript;
          if (!bind) throw new Error("Wait for the script editor to connect.");
          const result = await bind(entry, sessionId, sessionScopeKey);
          if (result.status !== "completed") throw new Error(result.message ?? "Could not open the script.");
          focusOrOpenScriptEditor(kernel.layout);
          toast.success("Script opened", "Review the code and choose Apply to Scene.");
          return;
        }
        if (action.kind === "open-project") {
          await kernel.commands.execute(
            "workspace.open-project",
            createCommandContext("explorer", kernel, {
              input: { path: entry.absolute_path },
            }),
          );
          return;
        }
        if (action.kind === "load-field-state") {
          await kernel.commands.execute(
            "study.load-field-state",
            createCommandContext("explorer", kernel, {
              input: { path: entry.absolute_path },
            }),
          );
        }
      } catch (err) {
        setActionError(
          err instanceof Error ? err.message : "Workspace action failed.",
        );
      }
    },
    [kernel, resource.data?.session_id, sessionId, sessionScopeKey],
  );

  const handleOpenServerBrowser = useCallback(() => {
    if (!kernel.requestServerFileBrowser) return;
    void kernel
      .requestServerFileBrowser({
        allowCreateFolder: true,
        allowUpload: true,
        initialPath: resource.data?.session_dir ?? null,
        mode: hasActiveSession ? "browse-session" : "browse",
        sessionId: sessionId ?? undefined,
        title: hasActiveSession ? "Session Directory" : "Server Files",
      })
      .catch(() => undefined);
  }, [hasActiveSession, kernel, resource.data?.session_dir, sessionId]);

  // ADR 0039: sessionless state renders EmptyState with zero mutation controls
  // and zero `/v2/sessions/current/*` requests.
  if (!hasActiveSession) {
    return (
      <div
        className="fm-session-files"
        data-sessionless="true"
        data-slot="session-files-panel"
      >
        <EmptyState
          action={
            kernel.requestServerFileBrowser ? (
              <Button
                onClick={handleOpenServerBrowser}
                size="sm"
                type="button"
                variant="secondary"
              >
                <ExternalLink size={13} aria-hidden="true" />
                <span>Browse Server Files…</span>
              </Button>
            ) : undefined
          }
          description="Start or open a simulation session to upload meshes, field states, scripts, and data directly into its working directory."
          heading="No active session"
          icon={<FolderOpen size={22} aria-hidden="true" />}
          size="compact"
        />
      </div>
    );
  }

  const entries = resource.data?.entries ?? [];

  return (
    <div
      aria-label="Session files"
      className="fm-session-files"
      data-drag-active={dragActive ? "true" : undefined}
      data-slot="session-files-panel"
      onDragEnter={handleDragEnter}
      onDragLeave={handleDragLeave}
      onDragOver={handleDragOver}
      onDrop={handleDrop}
    >
      {/* Toolbar */}
      <div className="fm-session-files__toolbar">
        <div className="fm-session-files__toolbar-actions">
          <input
            aria-hidden="true"
            className="sr-only"
            multiple
            onChange={handleFileInputChange}
            ref={fileInputRef}
            tabIndex={-1}
            type="file"
          />
          <Button
            onClick={() => fileInputRef.current?.click()}
            size="sm"
            type="button"
            variant="primary"
          >
            <Upload size={13} aria-hidden="true" />
            <span>Upload files…</span>
          </Button>
          <Button
            aria-label="New folder in session"
            disabled={mutating}
            onClick={() => {
              setCreatingFolder((prev) => !prev);
              setRenamingEntry(null);
              setNewFolderName("");
              setActionError(null);
            }}
            size="icon"
            title="New folder"
            type="button"
            variant="ghost"
          >
            <FolderPlus size={14} aria-hidden="true" />
          </Button>
          <Button
            aria-label="Refresh session files"
            onClick={() => resource.refetch()}
            size="icon"
            title="Refresh"
            type="button"
            variant="ghost"
          >
            <RefreshCw size={13} aria-hidden="true" />
          </Button>
          {kernel.requestServerFileBrowser ? (
            <Button
              aria-label="Open in Server File Browser"
              onClick={handleOpenServerBrowser}
              size="icon"
              title="Open in Server Browser"
              type="button"
              variant="ghost"
            >
              <ExternalLink size={13} aria-hidden="true" />
            </Button>
          ) : null}
        </div>

        <select
          aria-label="Upload conflict policy"
          className="fm-session-files__policy-select"
          onChange={(event) =>
            setConflictPolicy(event.target.value as SessionUploadPolicyChoice)
          }
          title="Existing file conflict behavior"
          value={conflictPolicy}
        >
          <option value="fail">Ask on conflict</option>
          <option value="auto_rename">Keep both</option>
          <option value="overwrite">Overwrite</option>
        </select>
      </div>

      {/* Relative breadcrumbs */}
      <nav aria-label="Session folder path" className="fm-session-files__breadcrumbs">
        {breadcrumbs.map((segment, index) => (
          <span className="fm-file-browser__breadcrumb-item" key={segment.relPath || "."}>
            {index > 0 ? (
              <ChevronRight
                size={11}
                aria-hidden="true"
                className="fm-file-browser__breadcrumb-sep"
              />
            ) : null}
            <button
              aria-current={segment.isCurrent ? "location" : undefined}
              className="fm-file-browser__breadcrumb-btn"
              data-current={segment.isCurrent ? "true" : undefined}
              disabled={segment.isCurrent}
              onClick={() => setCurrentRelPath(segment.relPath)}
              type="button"
            >
              {segment.label}
            </button>
          </span>
        ))}
      </nav>

      {/* Inline mkdir / rename forms */}
      {creatingFolder ? (
        <form
          className="fm-session-files__inline-form"
          onSubmit={(event) => void handleCreateFolderSubmit(event)}
        >
          <Input
            aria-label="Session folder name"
            autoFocus
            className="fm-file-browser__inline-input"
            onChange={(event) => setNewFolderName(event.target.value)}
            placeholder="inputs"
            value={newFolderName}
          />
          <Button disabled={mutating} size="sm" type="submit" variant="primary">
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
          className="fm-session-files__inline-form"
          onSubmit={(event) => void handleRenameSubmit(event)}
        >
          <Input
            aria-label="New file name"
            autoFocus
            className="fm-file-browser__inline-input"
            onChange={(event) => setRenameDraft(event.target.value)}
            value={renameDraft}
          />
          <Button disabled={mutating} size="sm" type="submit" variant="primary">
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

      {/* Upload queue */}
      <SessionFilesUploadQueue
        items={queueItems}
        onCancelItem={handleCancelUpload}
        onDismissItem={handleDismissUpload}
        onResolveConflict={handleResolveConflict}
        onRetryItem={handleRetryUpload}
      />

      {actionError || resource.error ? (
        <div className="fm-file-browser__error" role="alert">
          {actionError ?? resource.error?.message ?? "Failed to load session files."}
        </div>
      ) : null}

      {resource.data ? (
        <div className="fm-session-files__summary">
          <span>
            {entries.length} {entries.length === 1 ? "item" : "items"}
          </span>
          <span>
            {formatByteSize(resource.data.total_bytes)} · max{" "}
            {formatByteSize(resource.data.max_upload_bytes)}
          </span>
        </div>
      ) : null}

      {/* File list */}
      <div className="fm-session-files__list-wrap">
        {resource.status === "loading" && entries.length === 0 ? (
          <div className="fm-file-browser__loading">Loading session files…</div>
        ) : entries.length === 0 ? (
          <EmptyState
            description="Drag & drop files here or click Upload files… to add meshes, scripts, or field states to this session."
            heading="Session directory is empty"
            icon={<Upload size={20} aria-hidden="true" />}
            size="compact"
          />
        ) : (
          <ul className="fm-session-files__list">
            {entries.map((entry) => {
              const { stem, extension } = splitFileNameForDisplay(entry.name);
              const workspaceAction = resolveSessionFileWorkspaceAction(entry);
              return (
                <li
                  className="fm-session-files__row"
                  data-entry-kind={entry.kind}
                  key={entry.relative_path}
                >
                  <button
                    className="fm-session-files__row-main"
                    onClick={() => {
                      if (entry.kind === "dir") {
                        setCurrentRelPath(entry.relative_path);
                      } else {
                        void handleCopyPath(entry);
                      }
                    }}
                    title={entry.relative_path}
                    type="button"
                  >
                    {sessionEntryIcon(entry.kind)}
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
                  </button>

                  <div className="fm-session-files__row-meta">
                    {entry.kind !== "dir" ? (
                      <span className="fm-session-files__row-size">
                        {formatByteSize(entry.size_bytes)}
                      </span>
                    ) : null}
                    <div className="fm-session-files__row-actions">
                      <Button
                        aria-label={`Copy relative path for ${entry.name}`}
                        onClick={() => void handleCopyPath(entry)}
                        size="icon"
                        title="Copy relative path"
                        type="button"
                        variant="ghost"
                      >
                        <Copy size={12} aria-hidden="true" />
                      </Button>
                      {entry.kind !== "dir" ? (
                        <Button
                          aria-label={`Download ${entry.name}`}
                          onClick={() => void handleDownload(entry)}
                          size="icon"
                          title="Download"
                          type="button"
                          variant="ghost"
                        >
                          <Download size={12} aria-hidden="true" />
                        </Button>
                      ) : null}
                      {workspaceAction ? (
                        <Button
                          aria-label={`${workspaceAction.label}: ${entry.name}`}
                          onClick={() => void handleUseInWorkspace(entry)}
                          size="icon"
                          title={workspaceAction.label}
                          type="button"
                          variant="ghost"
                        >
                          <Play size={12} aria-hidden="true" />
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
                            <Pencil size={12} aria-hidden="true" />
                          </Button>
                          <Button
                            aria-label={`Delete ${entry.name}`}
                            onClick={() => setPendingDelete(entry)}
                            size="icon"
                            title="Delete"
                            type="button"
                            variant="ghost"
                          >
                            <Trash2 size={12} aria-hidden="true" />
                          </Button>
                        </>
                      ) : null}
                    </div>
                  </div>
                </li>
              );
            })}
          </ul>
        )}
      </div>

      {/* Delete confirmation AlertDialog */}
      <AlertDialog
        open={pendingDelete !== null}
        onOpenChange={(nextOpen) => {
          if (!nextOpen) setPendingDelete(null);
        }}
      >
        <AlertDialogContent data-slot="session-files-delete-alert">
          <AlertDialogHeader>
            <AlertDialogTitle>Delete session file?</AlertDialogTitle>
            <AlertDialogDescription>
              Permanently remove <code>{pendingDelete?.relative_path}</code> from
              this session&apos;s working directory?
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
    </div>
  );
}
