"use client";

import { useRef, useState } from "react";
import { ArrowRight, ExternalLink, X } from "lucide-react";

import { Button } from "@/shared/ui/Button";

import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/shared/ui/Dialog";
import { StudyIllustration } from "./StudyIllustration";
import { StatusPill } from "../ui/StatusPill";
import { sessionPillStatus } from "./ActiveSessions.model";

export interface ActiveSession {
  readonly sessionId: string;
  readonly sessionScope?: string | null;
  readonly name: string;
  /** Session lifecycle word from the session list, shown as reported. */
  readonly status: string;
  /** The session the workspace behind Home shows. */
  readonly current: boolean;
}

export interface ActiveSessionsProps {
  readonly sessions: readonly ActiveSession[];
  /** Leaves Home for the workspace of the chosen (or current) session. */
  readonly onOpen: (sessionId?: string) => void;
  /** Closes/deletes a live session on this backend. */
  readonly onClose?: (sessionId: string, sessionScope?: string | null) => Promise<void> | void;
}

export function ActiveSessions({ sessions, onOpen, onClose }: ActiveSessionsProps) {
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [target, setTarget] = useState<ActiveSession | null>(null);
  const [busy, setBusy] = useState(false);
  const closing = useRef(false);
  const [error, setError] = useState<string | null>(null);
  const cancel = useRef<HTMLButtonElement>(null);
  const closeButton = useRef<HTMLButtonElement>(null);
  const session =
    sessions.find((item) => item.sessionId === selectedId) ??
    sessions.find((item) => item.current) ??
    sessions[0];
  if (!session) return null;
  const name = session.name || "Untitled simulation";
  const changed =
    target &&
    !sessions.some(
      (item) => item.sessionId === target.sessionId && item.sessionScope === target.sessionScope,
    );
  const close = async () => {
    if (!target || changed || !onClose || closing.current) return;
    closing.current = true;
    setBusy(true);
    setError(null);
    try {
      await onClose(target.sessionId, target.sessionScope);
      setTarget(null);
    } catch (reason) {
      setError(
        reason instanceof Error
          ? reason.message
          : "Close failed. Refresh the session list and try again.",
      );
    } finally {
      closing.current = false;
      setBusy(false);
    }
  };

  return (
    <section
      aria-labelledby="fm-start-sessions-title"
      className="fm-overview-hero"
      data-start-active-sessions=""
      data-session-id={session.sessionId}
      data-session-current={session.current}
    >
      <div className="fm-overview-hero__copy">
        <div className="fm-overview-hero__kicker">
          <h2 id="fm-start-sessions-title">Active simulations</h2>
          {sessions.length > 1 && (
            <select
              value={session.sessionId}
              aria-label="Choose an active simulation"
              onChange={(event) => setSelectedId(event.target.value)}
            >
              {sessions.map((item) => (
                <option key={item.sessionId} value={item.sessionId}>
                  {item.name || "Untitled simulation"} · {item.sessionId}
                </option>
              ))}
            </select>
          )}
        </div>
        <h3 title={name}>{name}</h3>
        <div className="fm-overview-hero__meta">
          <StatusPill
            label={session.status}
            title={session.status}
            status={sessionPillStatus(session.status)}
          />
          <code title={session.sessionId}>{session.sessionId}</code>
        </div>
        <div className="fm-overview-actions">
          <Button type="button" variant="primary" onClick={() => onOpen(session.sessionId)}>
            Open simulation <ArrowRight aria-hidden="true" size={15} />
          </Button>
          <Button
            onClick={() =>
              window.open(
                "/session/" + encodeURIComponent(session.sessionId),
                "_blank",
                "noopener,noreferrer",
              )
            }
            type="button"
            variant="secondary"
          >
            <ExternalLink size={14} aria-hidden="true" /> Open in new tab
          </Button>
          {onClose && (
            <Button
              aria-label={"Close " + name}
              ref={closeButton}
              type="button"
              variant="ghost"
              aria-haspopup="dialog"
              onClick={() => {
                setError(null);
                setTarget(session);
              }}
            >
              <X size={14} aria-hidden="true" /> Close
            </Button>
          )}
        </div>
      </div>
      <StudyIllustration />
      <Dialog
        open={!!target}
        onOpenChange={(open) => {
          if (!open && !busy) setTarget(null);
        }}
      >
        <DialogContent
          className="fm-home-dialog"
          onOpenAutoFocus={(event) => {
            event.preventDefault();
            cancel.current?.focus();
          }}
          onCloseAutoFocus={(event) => {
            event.preventDefault();
            closeButton.current?.focus();
          }}
        >
          <DialogHeader>
            <DialogTitle>Close {target?.name || "Untitled simulation"}?</DialogTitle>
            <DialogDescription>
              This closes the session on the server for everyone using it. A running calculation may
              stop and unsaved changes may be lost.
            </DialogDescription>
          </DialogHeader>
          {target && <code>{target.sessionId}</code>}
          {changed && <p role="alert">This session changed or closed. Cancel and select it again.</p>}
          {error && <p role="alert">{error}</p>}
          <DialogFooter>
            <Button type="button" ref={cancel} disabled={busy} onClick={() => setTarget(null)}>
              Cancel
            </Button>
            <Button
              type="button"
              disabled={busy || !!changed}
              variant="danger"
              onClick={() => void close()}
            >
              {busy ? "Closing…" : "Close simulation"}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </section>
  );
}
