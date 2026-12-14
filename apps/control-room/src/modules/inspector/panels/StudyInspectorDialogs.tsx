"use client";

import { FolderOpen } from "lucide-react";
import { useState } from "react";

import type { CheckpointEntry, SessionImportInspectResponse } from "@/kernel/api/apiTypes";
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
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/shared/ui/Select";

export function RestoreCheckpointDialog({
  checkpoints,
  onConfirm,
  onOpenChange,
  onSelectCheckpoint,
  open,
  selectedCheckpointId,
}: {
  checkpoints: CheckpointEntry[];
  onConfirm: (checkpointId: string) => void;
  onOpenChange: (open: boolean) => void;
  onSelectCheckpoint: (checkpointId: string) => void;
  open: boolean;
  selectedCheckpointId: string | null;
}) {
  const checkpoint =
    checkpoints.find((entry) => entry.checkpoint_id === selectedCheckpointId) ??
    checkpoints[0] ??
    null;

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="fm-study-command-dialog" aria-describedby="fm-restore-checkpoint-description">
        <DialogHeader>
          <DialogTitle>Restore checkpoint</DialogTitle>
          <DialogDescription id="fm-restore-checkpoint-description">
            {checkpoint
              ? `${checkpoint.resume_class} resume from ${checkpoint.checkpoint_id}`
              : "No checkpoint selected."}
          </DialogDescription>
        </DialogHeader>
        <div className="fm-dialog__body">
          {checkpoints.length > 0 ? (
            <div className="fm-study-checkpoint-list" role="listbox">
              {checkpoints.map((entry) => (
                <Button
                  key={entry.checkpoint_id}
                  aria-selected={entry.checkpoint_id === checkpoint?.checkpoint_id}
                  className="fm-study-checkpoint-list__item"
                  data-selected={
                    entry.checkpoint_id === checkpoint?.checkpoint_id
                      ? "true"
                      : undefined
                  }
                  role="option"
                  size="sm"
                  type="button"
                  variant="ghost"
                  onClick={() => onSelectCheckpoint(entry.checkpoint_id)}
                >
                  <span>{entry.checkpoint_id}</span>
                  <small>
                    {entry.resume_class} · step {entry.step}
                  </small>
                </Button>
              ))}
            </div>
          ) : null}
          <dl className="fm-dialog__details">
            <CommandDetailRow
              label="Checkpoint"
              value={checkpoint?.checkpoint_id ?? "—"}
            />
            <CommandDetailRow
              label="Resume class"
              value={checkpoint?.resume_class ?? "—"}
            />
            <CommandDetailRow label="Source" value={checkpoint?.source ?? "—"} />
            <CommandDetailRow
              label="Step"
              value={
                checkpoint?.step === null || checkpoint?.step === undefined
                  ? "—"
                  : String(checkpoint.step)
              }
            />
            <CommandDetailRow
              label="Stage ID"
              value={checkpoint?.stage_id ?? "—"}
            />
            <CommandDetailRow
              label="Command ID"
              value={checkpoint?.command_id ?? "—"}
            />
            <CommandDetailRow label="Run ID" value={checkpoint?.run_id ?? "—"} />
            <CommandDetailRow
              label="Backend"
              value={checkpoint?.backend_family ?? "—"}
            />
            <CommandDetailRow
              label="Mesh revision"
              value={
                checkpoint?.mesh_revision == null
                  ? "—"
                  : String(checkpoint.mesh_revision)
              }
            />
            <CommandDetailRow
              label="Field revision"
              value={
                checkpoint?.field_revision == null
                  ? "—"
                  : String(checkpoint.field_revision)
              }
            />
            <CommandDetailRow
              label="Scene revision"
              value={
                checkpoint?.scene_revision == null
                  ? "—"
                  : String(checkpoint.scene_revision)
              }
            />
            <CommandDetailRow
              label="Vector count"
              value={checkpoint ? String(checkpoint.vector_count) : "—"}
            />
            <CommandDetailRow
              label="Artifact"
              value={checkpoint?.artifact_ref ?? "—"}
            />
            <CommandDetailRow
              label="Checksum"
              value={checkpoint?.checksum ?? "—"}
            />
          </dl>
        </div>
        <DialogFooter>
          <Button
            type="button"
            variant="secondary"
            onClick={() => onOpenChange(false)}
          >
            Cancel
          </Button>
          <Button
            type="button"
            disabled={!checkpoint}
            onClick={() => {
              if (checkpoint) onConfirm(checkpoint.checkpoint_id);
            }}
          >
            Restore
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

export function ImportStateDialog({
  canBrowseServer = false,
  error,
  fileName,
  inspection,
  inspecting,
  onBrowseServerFile,
  onConfirm,
  onFileSelected,
  onOpenChange,
  onRestoreModeChange,
  onServerPathSelected,
  open,
  restoreMode,
  serverPath = null,
  uploadProgress = null,
}: {
  canBrowseServer?: boolean;
  error: string | null;
  fileName: string | null;
  inspection: SessionImportInspectResponse["inspection"] | null;
  inspecting: boolean;
  onBrowseServerFile?: () => void | Promise<void>;
  onConfirm: () => void;
  onFileSelected: (file: File | null) => void;
  onOpenChange: (open: boolean) => void;
  onRestoreModeChange: (mode: string) => void;
  onServerPathSelected?: (path: string) => void;
  open: boolean;
  restoreMode: string;
  serverPath?: string | null;
  uploadProgress?: number | null;
}) {
  const [manualServerPath, setManualServerPath] = useState(serverPath ?? "");
  const [prevServerPath, setPrevServerPath] = useState(serverPath);
  if (serverPath !== prevServerPath) {
    setPrevServerPath(serverPath);
    if (serverPath) {
      setManualServerPath(serverPath);
    }
  }

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="fm-study-command-dialog" aria-describedby="fm-import-state-description">
        <DialogHeader>
          <DialogTitle>Import state</DialogTitle>
          <DialogDescription id="fm-import-state-description">
            {fileName ?? "Choose a .fms file from the server or upload from your computer before committing import."}
          </DialogDescription>
        </DialogHeader>
        <div className="fm-dialog__body">
          {onBrowseServerFile || onServerPathSelected ? (
            <div className="flex flex-col gap-1.5" data-slot="import-state-server-picker">
              <span className="text-xs font-medium text-fm-secondary">
                From server / session (.fms)
              </span>
              <div className="flex items-center gap-1.5">
                {onServerPathSelected ? (
                  <Input
                    aria-label="Server FMS path"
                    className="flex-1 font-mono text-xs"
                    disabled={inspecting}
                    placeholder="/data/projects/run.fms"
                    spellCheck={false}
                    type="text"
                    value={manualServerPath}
                    onChange={(event) => setManualServerPath(event.target.value)}
                  />
                ) : null}
                {onBrowseServerFile && canBrowseServer ? (
                  <Button
                    disabled={inspecting}
                    size="sm"
                    type="button"
                    variant="secondary"
                    onClick={() => void onBrowseServerFile()}
                  >
                    <FolderOpen aria-hidden="true" size={14} />
                    <span>Browse server…</span>
                  </Button>
                ) : null}
                {onServerPathSelected ? (
                  <Button
                    disabled={inspecting || manualServerPath.trim().length === 0}
                    size="sm"
                    type="button"
                    variant="secondary"
                    onClick={() => onServerPathSelected(manualServerPath.trim())}
                  >
                    Inspect
                  </Button>
                ) : null}
              </div>
            </div>
          ) : null}
          <div className="flex flex-col gap-1">
            {onBrowseServerFile || onServerPathSelected ? (
              <span className="text-xs font-medium text-fm-secondary">
                Or upload from computer (.fms)
              </span>
            ) : null}
            <Input
              aria-label="FMS file"
              accept=".fms,application/octet-stream"
              className="fm-study-file-input"
              type="file"
              onChange={(event) => {
                onFileSelected(event.currentTarget.files?.[0] ?? null);
              }}
            />
          </div>
          {uploadProgress !== null ? (
            <div className="flex flex-col gap-1">
              <div className="flex items-center justify-between text-xs text-fm-secondary">
                <span>Uploading archive to server…</span>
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
          {inspecting ? (
            <p className="fm-dialog__description">Inspecting .fms file…</p>
          ) : null}
          {error ? <pre className="fm-dialog__error">{error}</pre> : null}
          {inspection ? (
            <>
              <dl className="fm-dialog__details">
                <CommandDetailRow label="Session" value={inspection.session_id} />
                <CommandDetailRow label="Name" value={inspection.name} />
                <CommandDetailRow
                  label="Restore class"
                  value={inspection.restore_class}
                />
                <CommandDetailRow label="Profile" value={inspection.profile} />
                <CommandDetailRow
                  label="Runs"
                  value={String(inspection.run_count)}
                />
                <CommandDetailRow
                  label="Size"
                  value={`${inspection.total_size_bytes} bytes`}
                />
                <CommandDetailRow label="Saved" value={inspection.saved_at} />
                <CommandDetailRow
                  label="Latest checkpoint"
                  value={inspection.latest_checkpoint?.checkpoint_id ?? "—"}
                />
                <CommandDetailRow
                  label="Checkpoint step"
                  value={
                    inspection.latest_checkpoint?.step == null
                      ? "—"
                      : String(inspection.latest_checkpoint.step)
                  }
                />
                <CommandDetailRow
                  label="Warnings"
                  value={
                    inspection.warnings.length > 0
                      ? inspection.warnings.join("; ")
                      : "—"
                  }
                />
              </dl>
              <div className="fm-study-select">
                <span>Restore mode</span>
                <Select value={restoreMode} onValueChange={onRestoreModeChange}>
                  <SelectTrigger aria-label="Restore mode" density="compact">
                    <SelectValue />
                  </SelectTrigger>
                  <SelectContent>
                    <SelectItem value="resume">resume</SelectItem>
                    <SelectItem value="initial_condition">initial_condition</SelectItem>
                    <SelectItem value="config_only">config_only</SelectItem>
                  </SelectContent>
                </Select>
              </div>
            </>
          ) : null}
        </div>
        <DialogFooter>
          <Button
            type="button"
            variant="secondary"
            onClick={() => onOpenChange(false)}
          >
            Cancel
          </Button>
          <Button
            type="button"
            disabled={!inspection || inspecting}
            onClick={onConfirm}
          >
            Import
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

function CommandDetailRow({ label, value }: { label: string; value: string }) {
  return (
    <div className="fm-dialog__details-row">
      <dt className="fm-dialog__details-label">{label}</dt>
      <dd className="fm-dialog__details-value">{value}</dd>
    </div>
  );
}
