"use client";

import { Archive, Loader2 } from "lucide-react";

import { Button } from "@/shared/ui/Button";
import { cn } from "@/shared/utils/className";

import { formatBytes, formatOpened, shortenPath } from "../model/recentIndex";
import type { ApiWorkspaceArchivedResult } from "../model/workspaceApiTypes";
import { FilenameLabel } from "./filenameParts";

export interface ArchivedResultRowProps {
  readonly entry: ApiWorkspaceArchivedResult;
  readonly busy: boolean;
  readonly disabled: boolean;
  readonly onOpen: (entry: ApiWorkspaceArchivedResult) => void;
}

/** An indexed TrueNAS archive. Reading the row never restores its contents. */
export function ArchivedResultRow({ entry, busy, disabled, onOpen }: ArchivedResultRowProps) {
  return (
    <li
      aria-busy={busy || undefined}
      className={cn("fm-start-row", "fm-start-row--archived-result")}
      data-archive-id={entry.id}
      data-kind="archived-result"
    >
      <span aria-hidden="true" className="fm-start-thumb fm-start-thumb--row fm-start-thumb--script">
        <Archive size={16} />
      </span>
      <span className="fm-start-row__main">
        <span className="fm-start-row__name">
          <FilenameLabel className="fm-start-row__name-text" value={entry.name} />
          <span className="fm-start-badge fm-start-badge--archive">TrueNAS</span>
        </span>
        <span className="fm-start-row__path" title={entry.source_folder}>
          Run {entry.run_id} · {shortenPath(entry.source_folder, 4)}
        </span>
      </span>
      <span className="fm-start-row__size">{formatBytes(entry.archive_bytes)}</span>
      <span className="fm-start-row__opened">{formatOpened(entry.completed_at)}</span>
      <Button
        aria-busy={busy || undefined}
        aria-label={
          busy
            ? `Restoring ${entry.name} from TrueNAS archive`
            : `Open ${entry.name} from TrueNAS archive`
        }
        data-action="restore-archived-result"
        disabled={disabled}
        onClick={() => onOpen(entry)}
        size="sm"
        title={busy ? "Restoring the archived result" : "Restore and open this result"}
        type="button"
        variant="secondary"
      >
        {busy ? <Loader2 aria-hidden="true" className="animate-spin" size={14} /> : null}
        {busy ? "Restoring…" : "Open"}
      </Button>
    </li>
  );
}
