"use client";

import { RefreshWarning } from "../ui/RefreshWarning";
import { FilePen, Loader2 } from "lucide-react";
import { useRef, useState } from "react";

import type { WorkspaceDraft } from "@/kernel/api/apiTypes";
import { Button } from "@/shared/ui/Button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/shared/ui/Dialog";

import { formatOpened, shortenPath } from "../model/recentIndex";
import { useWorkspaceDrafts } from "../model/useWorkspaceDrafts";
import { SectionHeader } from "../ui/SectionHeader";

export interface UnsavedDraftsProps {
  /** Changes when a session opens or closes. */
  readonly sessionsKey: string;
  /** Leaves Home for the session that now holds the draft. */
  readonly onRestored: (sessionId: string) => void;
}

const draftName = (draft: WorkspaceDraft): string => draft.name.trim() || "Untitled simulation";

function draftDetail(draft: WorkspaceDraft): string {
  const objects = `${draft.object_count} ${draft.object_count === 1 ? "object" : "objects"}`;
  return draft.script_path ? `${objects} · ${shortenPath(draft.script_path, 4)}` : objects;
}

/** Unsaved edits of closed sessions. Draws nothing when there are none. */
export function UnsavedDrafts({ sessionsKey, onRestored }: UnsavedDraftsProps) {
  const { drafts, retry, error: loadError, restore, discard } = useWorkspaceDrafts(sessionsKey);
  const [busyId, setBusyId] = useState<string | null>(null);
  const [target, setTarget] = useState<WorkspaceDraft | null>(null);
  const [error, setError] = useState<string | null>(null);
  const cancel = useRef<HTMLButtonElement>(null);
  const running = useRef(false);

  const run = async (draft: WorkspaceDraft, action: () => Promise<void>) => {
    if (running.current) return;
    running.current = true;
    setBusyId(draft.id);
    setError(null);
    try {
      await action();
    } catch (reason) {
      setError(reason instanceof Error ? reason.message : String(reason));
    } finally {
      running.current = false;
      setBusyId(null);
      setTarget(null);
    }
  };

  const message = error ?? (retry ? null : loadError);
  const missing = target && !drafts.some(entry => entry.id === target.id);
  if (!drafts.length && !message && !target && !retry) return null;

  return (
    <section aria-labelledby="fm-start-drafts-title" className="fm-start-section fm-overview-drafts">
      <SectionHeader id="fm-start-drafts-title" title="Unsaved changes" />
      <RefreshWarning label={loadError ?? "Could not refresh unsaved changes."} retry={retry} />
      {drafts.length ? (
        <ul aria-labelledby="fm-start-drafts-title" className="fm-start-list fm-start-list--drafts">
          {drafts.map((draft) => {
            const name = draftName(draft);
            const busy = busyId === draft.id;
            return (
              <li
                aria-busy={busy || undefined}
                className="fm-start-row fm-start-row--draft"
                data-draft-id={draft.id}
                key={draft.id}
              >
                <span
                  aria-hidden="true"
                  className="fm-start-thumb fm-start-thumb--row fm-start-thumb--script"
                >
                  <FilePen size={16} />
                </span>
                <span className="fm-start-row__main">
                  <span className="fm-start-row__name">
                    <span className="fm-start-row__name-text" title={name}>
                      {name}
                    </span>
                  </span>
                  <span className="fm-start-row__path" title={draft.script_path ?? undefined}>
                    {draftDetail(draft)}
                  </span>
                </span>
                <span className="fm-start-row__opened">{formatOpened(draft.updated_at)}</span>
                <span className="fm-start-row__actions">
                  <Button
                    aria-label={`Restore ${name}`}
                    disabled={busyId !== null}
                    onClick={() =>
                      void run(draft, async () => onRestored(await restore(draft.id)))
                    }
                    size="sm"
                    type="button"
                    variant="secondary"
                  >
                    {busy ? <Loader2 aria-hidden="true" className="animate-spin" size={14} /> : null}
                    Restore
                  </Button>
                  <Button
                    aria-haspopup="dialog"
                    aria-label={`Discard ${name}`}
                    disabled={busyId !== null}
                    onClick={() => setTarget(draft)}
                    size="sm"
                    type="button"
                    variant="ghost"
                  >
                    Discard
                  </Button>
                </span>
              </li>
            );
          })}
        </ul>
      ) : null}
      {message ? (
        <div className="fm-start-notice fm-start-notice--warning" role="alert">
          {message}
        </div>
      ) : null}
      <Dialog
        onOpenChange={(open) => {
          if (!open && busyId === null) setTarget(null);
        }}
        open={target !== null}
      >
        <DialogContent
          className="fm-home-dialog"
          onOpenAutoFocus={(event) => {
            event.preventDefault();
            cancel.current?.focus();
          }}
        >
          <DialogHeader>
            <DialogTitle>Discard changes to {target ? draftName(target) : ""}?</DialogTitle>
            <DialogDescription>
              {missing ? "This draft was opened or discarded elsewhere." :
                "The unsaved changes are deleted and cannot be recovered. Saved projects, scripts and results stay."}
            </DialogDescription>
          </DialogHeader>
          <DialogFooter>
            <Button
              disabled={busyId !== null}
              onClick={() => setTarget(null)}
              ref={cancel}
              type="button"
            >
              Cancel
            </Button>
            <Button
              disabled={busyId !== null || Boolean(missing) || Boolean(retry)}
              onClick={() => {
                if (target && !missing && !retry) void run(target, () => discard(target.id));
              }}
              type="button"
              variant="danger"
            >
              Discard changes
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </section>
  );
}
