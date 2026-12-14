"use client";

import { useState } from "react";
import { RotateCcw, X } from "lucide-react";

import { Button } from "@/shared/ui/Button";
import { Progress } from "@/shared/ui/Progress";
import { formatByteSize } from "@/shared/files/ServerFileBrowserDialog.model";

import type {
  SessionUploadPolicyChoice,
  SessionUploadQueueItem,
} from "./SessionFilesPanel.model";

export interface SessionFilesUploadQueueProps {
  readonly items: readonly SessionUploadQueueItem[];
  readonly onCancelItem: (id: string) => void;
  readonly onDismissItem: (id: string) => void;
  readonly onResolveConflict: (
    id: string,
    decision: Exclude<SessionUploadPolicyChoice, "fail"> | "cancel",
    applyToAll: boolean,
  ) => void;
  readonly onRetryItem: (id: string) => void;
}

export function SessionFilesUploadQueue({
  items,
  onCancelItem,
  onDismissItem,
  onResolveConflict,
  onRetryItem,
}: SessionFilesUploadQueueProps) {
  const [applyToAll, setApplyToAll] = useState(false);

  if (items.length === 0) return null;

  const conflictCount = items.filter((item) => item.status === "conflict").length;

  return (
    <div
      aria-label="Session file upload queue"
      className="fm-upload-queue"
      data-slot="session-files-upload-queue"
    >
      {items.map((item) => {
        const progressPercent =
          item.status === "done"
            ? 100
            : item.fraction !== null
              ? Math.round(item.fraction * 100)
              : undefined;

        return (
          <div
            className="fm-upload-queue__item"
            data-status={item.status}
            key={item.id}
          >
            <div className="fm-upload-queue__row">
              <span className="fm-upload-queue__name" title={item.fileName}>
                {item.fileName}
              </span>
              <span className="fm-upload-queue__bytes">
                {item.status === "uploading"
                  ? `${formatByteSize(item.loaded)} / ${formatByteSize(item.total ?? item.sizeBytes)}`
                  : item.status === "done"
                    ? "Uploaded"
                    : item.status === "conflict"
                      ? "Already exists"
                      : item.status === "cancelled"
                        ? "Cancelled"
                        : item.status === "queued"
                          ? "Queued"
                          : "Failed"}
              </span>
              {item.status === "uploading" || item.status === "queued" ? (
                <Button
                  aria-label={`Cancel upload of ${item.fileName}`}
                  onClick={() => onCancelItem(item.id)}
                  size="icon"
                  title="Cancel upload"
                  type="button"
                  variant="ghost"
                >
                  <X size={12} aria-hidden="true" />
                </Button>
              ) : item.status === "error" || item.status === "cancelled" ? (
                <span>
                  <Button
                    aria-label={`Retry upload of ${item.fileName}`}
                    onClick={() => onRetryItem(item.id)}
                    size="icon"
                    title="Retry"
                    type="button"
                    variant="ghost"
                  >
                    <RotateCcw size={12} aria-hidden="true" />
                  </Button>
                  <Button
                    aria-label={`Dismiss ${item.fileName}`}
                    onClick={() => onDismissItem(item.id)}
                    size="icon"
                    title="Dismiss"
                    type="button"
                    variant="ghost"
                  >
                    <X size={12} aria-hidden="true" />
                  </Button>
                </span>
              ) : item.status === "done" ? (
                <Button
                  aria-label={`Dismiss ${item.fileName}`}
                  onClick={() => onDismissItem(item.id)}
                  size="icon"
                  title="Dismiss"
                  type="button"
                  variant="ghost"
                >
                  <X size={12} aria-hidden="true" />
                </Button>
              ) : null}
            </div>

            {item.status === "uploading" || item.status === "queued" ? (
              <Progress value={progressPercent} />
            ) : null}

            {item.error && item.status !== "conflict" ? (
              <div className="fm-upload-queue__error" role="alert">
                {item.error}
              </div>
            ) : null}

            {item.status === "conflict" ? (
              <div className="fm-upload-queue__conflict-actions" role="alert">
                <Button
                  onClick={() =>
                    onResolveConflict(item.id, "overwrite", applyToAll)
                  }
                  size="sm"
                  type="button"
                  variant="danger"
                >
                  Overwrite
                </Button>
                <Button
                  onClick={() =>
                    onResolveConflict(item.id, "auto_rename", applyToAll)
                  }
                  size="sm"
                  type="button"
                  variant="secondary"
                >
                  Keep both
                </Button>
                <Button
                  onClick={() => onResolveConflict(item.id, "cancel", applyToAll)}
                  size="sm"
                  type="button"
                  variant="ghost"
                >
                  Cancel
                </Button>
                {conflictCount > 1 || items.some((other) => other.status === "queued") ? (
                  <label className="fm-upload-queue__apply-all">
                    <input
                      checked={applyToAll}
                      onChange={(event) => setApplyToAll(event.target.checked)}
                      type="checkbox"
                    />
                    <span>Apply to all</span>
                  </label>
                ) : null}
              </div>
            ) : null}
          </div>
        );
      })}
    </div>
  );
}
