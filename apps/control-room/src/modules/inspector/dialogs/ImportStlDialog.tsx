"use client";

import { FolderOpen, Upload, X } from "lucide-react";
import {
  useCallback,
  useEffect,
  useId,
  useRef,
  useState,
  useSyncExternalStore,
} from "react";

import type { StreamingUploadHandle, SessionFileUploadResponse } from "@/kernel/api/apiTypes";
import {
  importStlDialogPrompt,
  type ImportStlDialogSubmission,
} from "@/kernel/authoring/importStlDialogStore";
import {
  resolveStlSessionRelativePath,
  STL_LENGTH_UNITS,
  stlScaleToSi,
  validateStlPathImport,
  type StlLengthUnit,
} from "@/kernel/authoring/importedStlImport";
import { useKernel, useOptionalKernel } from "@/kernel/KernelContext";
import { sessionRequestScopeKey } from "@/kernel/resources/sessionResourceIdentity";
import { useSessionResourceIdentity } from "@/kernel/resources/useSessionStatus";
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

export type ImportStlSourceTab = "server" | "upload";

export interface ImportStlDialogProps {
  readonly open: boolean;
  readonly initialPath?: string | null;
  readonly onSubmit: (submission: ImportStlDialogSubmission) => void;
  readonly onCancel: () => void;
}

function formatByteSize(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes < 0) return "0 B";
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KiB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MiB`;
}

export function ImportStlDialog({
  open,
  initialPath = null,
  onSubmit,
  onCancel,
}: ImportStlDialogProps) {
  const kernel = useOptionalKernel();
  const pathInputId = useId();
  const unitSelectId = useId();
  const scaleInputId = useId();
  const fileInputRef = useRef<HTMLInputElement | null>(null);
  const activeUploadRef = useRef<StreamingUploadHandle<SessionFileUploadResponse> | null>(null);

  const [tab, setTab] = useState<ImportStlSourceTab>(initialPath ? "server" : "server");
  const [serverPath, setServerPath] = useState(initialPath ?? "");
  const [selectedFile, setSelectedFile] = useState<File | null>(null);
  const [units, setUnits] = useState<StlLengthUnit>("nm");
  const [scaleText, setScaleText] = useState("1");
  const [busy, setBusy] = useState(false);
  const [uploadProgress, setUploadProgress] = useState<number | null>(null);
  const [error, setError] = useState<string | null>(null);

  const [prevOpen, setPrevOpen] = useState(open);
  const [prevInitialPath, setPrevInitialPath] = useState(initialPath);
  if (open !== prevOpen || initialPath !== prevInitialPath) {
    setPrevOpen(open);
    setPrevInitialPath(initialPath);
    if (open) {
      setTab("server");
      setServerPath(initialPath ?? "");
      setSelectedFile(null);
      setUnits("nm");
      setScaleText("1");
      setBusy(false);
      setUploadProgress(null);
      setError(null);
    }
  }

  useEffect(() => {
    return () => {
      activeUploadRef.current?.abort();
      activeUploadRef.current = null;
    };
  }, []);

  const parsedScale = Number(scaleText.trim());
  const effectiveSi =
    Number.isFinite(parsedScale) && parsedScale > 0
      ? stlScaleToSi(parsedScale, units)
      : null;

  const canBrowseServer = Boolean(kernel?.hasServerFileBrowserHost?.());

  const handleBrowseServer = useCallback(async () => {
    if (!kernel?.hasServerFileBrowserHost?.() || !kernel.requestServerFileBrowser) return;
    setError(null);
    try {
      const picked = await kernel.requestServerFileBrowser({
        mode: "open-file",
        title: "Select STL surface file",
        confirmLabel: "Select STL",
        initialPath: serverPath.trim() || undefined,
        extensions: [".stl"],
        allowUpload: true,
      });
      if (picked?.path) {
        setServerPath(picked.path);
        setTab("server");
      }
    } catch (err) {
      setError(
        err instanceof Error ? err.message : "Could not browse server files.",
      );
    }
  }, [kernel, serverPath]);

  const handleAbortUpload = useCallback(() => {
    activeUploadRef.current?.abort();
    activeUploadRef.current = null;
    setBusy(false);
    setUploadProgress(null);
  }, []);

  const handleConfirm = useCallback(async () => {
    setError(null);
    if (!Number.isFinite(parsedScale) || parsedScale <= 0 || effectiveSi === null) {
      setError("Scale must be a finite positive number.");
      return;
    }

    if (tab === "server") {
      const trimmed = serverPath.trim();
      const validationError = validateStlPathImport(trimmed, units, parsedScale);
      if (validationError) {
        setError(validationError);
        return;
      }

      let sessionDir: string | null = null;
      if (kernel?.api?.sessionFiles?.list) {
        try {
          const listing = await kernel.api.sessionFiles.list();
          sessionDir = listing.session_dir ?? null;
        } catch {
          sessionDir = null;
        }
      }
      const relative = resolveStlSessionRelativePath(trimmed, sessionDir);
      if (relative !== null) {
        onSubmit({
          kind: "session-path",
          relativePath: relative,
          units,
          scale: parsedScale,
        });
      } else {
        onSubmit({
          kind: "server-path",
          serverPath: trimmed,
          units,
          scale: parsedScale,
        });
      }
      return;
    }

    if (!selectedFile) {
      setError("Choose an STL file from your computer to upload.");
      return;
    }
    if (!selectedFile.name.toLowerCase().endsWith(".stl")) {
      setError("Choose an STL file ending in .stl.");
      return;
    }
    if (selectedFile.size <= 0) {
      setError("The selected STL file is empty.");
      return;
    }

    // Stream directly into the active session directory via multipart upload so
    // large STL meshes work smoothly over remote connections without base64 bloat.
    if (kernel?.api?.sessionFiles?.upload) {
      setBusy(true);
      setUploadProgress(0);
      try {
        const handle = kernel.api.sessionFiles.upload(selectedFile, {
          targetDir: "assets",
          conflictPolicy: "rename",
          onProgress: (progress) => {
            if (typeof progress.fraction === "number") {
              setUploadProgress(
                Math.max(0, Math.min(100, Math.round(progress.fraction * 100))),
              );
            }
          },
        });
        activeUploadRef.current = handle;
        const response = await handle.promise;
        activeUploadRef.current = null;
        const uploaded = response.uploaded?.[0];
        if (!uploaded?.relative_path) {
          throw new Error("Server upload completed without returning a session file path.");
        }
        setBusy(false);
        setUploadProgress(null);
        onSubmit({
          kind: "session-path",
          relativePath: uploaded.relative_path,
          units,
          scale: parsedScale,
        });
      } catch (err) {
        activeUploadRef.current = null;
        setBusy(false);
        setUploadProgress(null);
        if (err instanceof DOMException && err.name === "AbortError") {
          setError("Upload cancelled.");
          return;
        }
        setError(
          err instanceof Error ? err.message : "Could not upload STL file to session.",
        );
      }
      return;
    }

    onSubmit({
      kind: "file",
      file: selectedFile,
      units,
      scale: parsedScale,
    });
  }, [
    effectiveSi,
    kernel,
    onSubmit,
    parsedScale,
    selectedFile,
    serverPath,
    tab,
    units,
  ]);

  const handleClose = useCallback(() => {
    activeUploadRef.current?.abort();
    activeUploadRef.current = null;
    onCancel();
  }, [onCancel]);

  return (
    <Dialog
      open={open}
      onOpenChange={(nextOpen) => {
        if (!nextOpen) handleClose();
      }}
    >
      <DialogContent className="max-w-lg" data-slot="import-stl-dialog">
        <DialogHeader>
          <DialogTitle>Import STL Surface</DialogTitle>
          <DialogDescription>
            Choose an STL surface file from the backend server or upload one from your
            computer into the current session directory, then specify its coordinate units.
          </DialogDescription>
        </DialogHeader>

        <div className="flex flex-col gap-4 py-2">
          <div
            aria-label="STL source"
            className="grid grid-cols-2 gap-1 rounded border border-fm-subtle bg-fm-surface-sunken p-1"
            role="tablist"
          >
            <button
              aria-selected={tab === "server"}
              className={`flex items-center justify-center gap-1.5 rounded px-2.5 py-1.5 text-xs font-medium transition-colors ${
                tab === "server"
                  ? "bg-fm-surface-elevated text-fm-primary shadow-sm"
                  : "text-fm-secondary hover:text-fm-primary"
              }`}
              disabled={busy}
              role="tab"
              type="button"
              onClick={() => {
                setTab("server");
                setError(null);
              }}
            >
              <FolderOpen aria-hidden="true" size={14} />
              <span>Server / Session File</span>
            </button>
            <button
              aria-selected={tab === "upload"}
              className={`flex items-center justify-center gap-1.5 rounded px-2.5 py-1.5 text-xs font-medium transition-colors ${
                tab === "upload"
                  ? "bg-fm-surface-elevated text-fm-primary shadow-sm"
                  : "text-fm-secondary hover:text-fm-primary"
              }`}
              disabled={busy}
              role="tab"
              type="button"
              onClick={() => {
                setTab("upload");
                setError(null);
              }}
            >
              <Upload aria-hidden="true" size={14} />
              <span>Upload from Computer</span>
            </button>
          </div>

          {tab === "server" ? (
            <div className="flex flex-col gap-1.5">
              <label className="text-xs font-medium text-fm-primary" htmlFor={pathInputId}>
                Server or session-relative path (.stl)
              </label>
              <div className="flex items-center gap-2">
                <Input
                  className="flex-1 font-mono text-xs"
                  disabled={busy}
                  id={pathInputId}
                  placeholder="assets/waveguide.stl or /data/meshes/part.stl"
                  spellCheck={false}
                  type="text"
                  value={serverPath}
                  onChange={(event) => {
                    setServerPath(event.target.value);
                    setError(null);
                  }}
                />
                <Button
                  disabled={busy || !canBrowseServer}
                  size="sm"
                  title={
                    canBrowseServer
                      ? "Browse backend server and session files"
                      : "Server file browser is not mounted"
                  }
                  type="button"
                  variant="secondary"
                  onClick={() => void handleBrowseServer()}
                >
                  <FolderOpen aria-hidden="true" size={14} />
                  <span>Browse…</span>
                </Button>
              </div>
              <p className="m-0 text-xs text-fm-secondary">
                Files inside the current session directory are validated directly on the
                server without re-uploading bytes.
              </p>
            </div>
          ) : (
            <div className="flex flex-col gap-2">
              <input
                ref={fileInputRef}
                accept=".stl"
                aria-label="Choose STL file to upload"
                className="sr-only"
                data-testid="import-stl-file-input"
                type="file"
                onChange={(event) => {
                  const nextFile = event.target.files?.[0] ?? null;
                  setSelectedFile(nextFile);
                  setError(null);
                }}
              />
              <div className="flex items-center justify-between gap-2 rounded border border-dashed border-fm-subtle bg-fm-surface-sunken px-3 py-3">
                <div className="min-w-0 flex-1">
                  {selectedFile ? (
                    <>
                      <div className="truncate font-mono text-xs text-fm-primary">
                        {selectedFile.name}
                      </div>
                      <div className="text-xs text-fm-secondary">
                        {formatByteSize(selectedFile.size)}
                      </div>
                    </>
                  ) : (
                    <div className="text-xs text-fm-secondary">
                      Select a local .stl file to stream into the session assets folder.
                    </div>
                  )}
                </div>
                <Button
                  disabled={busy}
                  size="sm"
                  type="button"
                  variant="secondary"
                  onClick={() => fileInputRef.current?.click()}
                >
                  <Upload aria-hidden="true" size={14} />
                  <span>{selectedFile ? "Change file…" : "Choose .stl…"}</span>
                </Button>
              </div>

              {uploadProgress !== null ? (
                <div className="flex flex-col gap-1">
                  <div className="flex items-center justify-between text-xs text-fm-secondary">
                    <span>Uploading to session directory…</span>
                    <span className="font-mono">{uploadProgress}%</span>
                  </div>
                  <div
                    aria-valuemax={100}
                    aria-valuemin={0}
                    aria-valuenow={uploadProgress}
                    className="h-1.5 w-full overflow-hidden rounded bg-fm-surface-sunken"
                    role="progressbar"
                  >
                    <div
                      className="h-full bg-fm-accent transition-[width]"
                      style={{ width: `${uploadProgress}%` }}
                    />
                  </div>
                </div>
              ) : null}
            </div>
          )}

          <div className="grid grid-cols-2 gap-3">
            <div className="flex flex-col gap-1">
              <label className="text-xs font-medium text-fm-primary" htmlFor={unitSelectId}>
                Coordinate length unit
              </label>
              <select
                className="h-8 rounded border border-fm-subtle bg-fm-surface px-2 text-xs text-fm-primary"
                disabled={busy}
                id={unitSelectId}
                value={units}
                onChange={(event) => setUnits(event.target.value as StlLengthUnit)}
              >
                {STL_LENGTH_UNITS.map((unit) => (
                  <option key={unit} value={unit}>
                    {unit === "um" ? "µm (micrometres)" : unit}
                  </option>
                ))}
              </select>
            </div>
            <div className="flex flex-col gap-1">
              <label className="text-xs font-medium text-fm-primary" htmlFor={scaleInputId}>
                Scale multiplier
              </label>
              <Input
                disabled={busy}
                id={scaleInputId}
                inputMode="decimal"
                spellCheck={false}
                type="text"
                value={scaleText}
                onChange={(event) => {
                  setScaleText(event.target.value);
                  setError(null);
                }}
              />
            </div>
          </div>

          {effectiveSi !== null ? (
            <p className="m-0 font-mono text-xs text-fm-secondary">
              Effective SI coordinate scale: {effectiveSi.toExponential(3)} m / STL unit
            </p>
          ) : null}

          {error ? (
            <p className="m-0 rounded border border-red-500/40 bg-red-500/10 px-2.5 py-2 text-xs text-red-200" role="alert">
              {error}
            </p>
          ) : null}
        </div>

        <DialogFooter>
          {busy ? (
            <Button
              size="sm"
              type="button"
              variant="secondary"
              onClick={handleAbortUpload}
            >
              <X aria-hidden="true" size={14} />
              <span>Cancel Upload</span>
            </Button>
          ) : (
            <Button size="sm" type="button" variant="ghost" onClick={handleClose}>
              Cancel
            </Button>
          )}
          <Button
            disabled={busy}
            size="sm"
            type="button"
            variant="primary"
            onClick={() => void handleConfirm()}
          >
            {busy ? "Uploading…" : "Import STL"}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

export function ImportStlDialogHost() {
  const { api } = useKernel();
  const scopeKey = sessionRequestScopeKey(useSessionResourceIdentity());
  const store = importStlDialogPrompt(api);
  const request = useSyncExternalStore(
    store.subscribe,
    store.getSnapshot,
    store.getServerSnapshot,
  );
  const current = request?.scopeKey === scopeKey ? request : null;

  useEffect(() => store.mount(), [store]);
  useEffect(() => {
    if (request && request !== current) store.settle(request, null);
  }, [store, request, current]);

  return current ? (
    <ImportStlDialog
      initialPath={current.initialPath}
      open
      onCancel={() => store.settle(current, null)}
      onSubmit={(submission) => store.settle(current, submission)}
    />
  ) : null;
}
