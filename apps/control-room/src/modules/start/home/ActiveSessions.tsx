"use client";

import { ArrowRight, ExternalLink, X } from "lucide-react";

import { Button } from "@/shared/ui/Button";

import { SectionHeader } from "../ui/SectionHeader";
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
  readonly onClose?: (sessionId: string, sessionScope?: string | null) => void;
}

/**
 * Sessions open in this Fullmag instance, including ones a Python script
 * (`fm.connect()`) created. Home lies over the workspace while a session is
 * open, so any live session is one click away.
 */
export function ActiveSessions({ sessions, onOpen, onClose }: ActiveSessionsProps) {
  if (sessions.length === 0) return null;
  return (
    <section
      aria-labelledby="fm-start-sessions-title"
      className="fm-start-section"
      data-start-active-sessions=""
    >
      <SectionHeader id="fm-start-sessions-title" title="Active simulations" />
      {sessions.map((session) => (
        <div
          className="fm-start-continue"
          data-session-current={session.current ? "true" : "false"}
          data-session-id={session.sessionId}
          key={session.sessionId}
        >
          <div className="fm-start-continue__body">
            <h3 className="fm-start-continue__name">{session.name || "Untitled simulation"}</h3>
            <div className="fm-start-continue__progress">
              <StatusPill label={session.status} status={sessionPillStatus(session.status)} />
            </div>
            <div className="fm-start-continue__actions">
              <Button
                onClick={() => onOpen(session.sessionId)}
                type="button"
                variant={session.current ? "primary" : "secondary"}
              >
                <ArrowRight aria-hidden="true" size={14} />
                Open simulation
              </Button>
              <Button
                onClick={() => {
                  if (typeof window !== "undefined") {
                    window.open(
                      `/session/${encodeURIComponent(session.sessionId)}`,
                      "_blank",
                      "noopener,noreferrer",
                    );
                  }
                }}
                size="sm"
                type="button"
                variant="ghost"
              >
                <ExternalLink aria-hidden="true" size={13} />
                Open in new tab
              </Button>
              {onClose ? (
                <Button
                  aria-label={`Close ${session.name || "Untitled simulation"}`}
                  onClick={() => onClose(session.sessionId, session.sessionScope)}
                  size="sm"
                  type="button"
                  variant="ghost"
                >
                  <X aria-hidden="true" size={13} />
                  Close
                </Button>
              ) : null}
            </div>
          </div>
        </div>
      ))}
    </section>
  );
}
