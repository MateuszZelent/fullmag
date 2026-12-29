"use client";

import { useRef, useState } from "react";
import { ArrowRight, Box, ExternalLink, Maximize2, X } from "lucide-react";

import { useAuthenticatedBlobUrl } from "@/kernel/api/authenticatedMedia";
import type { ControlRoomApi } from "@/kernel/api/ControlRoomApi";
import { useOptionalKernel } from "@/kernel/KernelContext";
import { useOptionalRuntimeContext } from "@/kernel/runtime/useRuntimeContext";
import { Button } from "@/shared/ui/Button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/shared/ui/Dialog";
import { cn } from "@/shared/utils/className";

import { ProjectThumb } from "../ui/ProjectThumb";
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
  /** True when the backend can return a 3D preview PNG for this session. */
  readonly hasThumbnail?: boolean;
  /** Revision-stamped thumbnail URL returned by the API facade. */
  readonly thumbnailUrl?: string | null;
}

export interface ActiveSessionsProps {
  readonly sessions: readonly ActiveSession[];
  /** Leaves Home for the workspace of the chosen (or current) session. */
  readonly onOpen: (sessionId?: string) => void;
  /** Closes/deletes a live session on this backend. */
  readonly onClose?: (sessionId: string, sessionScope?: string | null) => Promise<void> | void;
}

function resolveAuthenticatedThumbPath(
  api: ControlRoomApi | null | undefined,
  src: string | null | undefined,
  requiresAuth: boolean,
): string | null {
  if (!api || !src) return null;
  const hasAuth = Boolean(api.getAuthToken()) || requiresAuth;
  if (!hasAuth) return null;
  if (src.startsWith("blob:") || src.startsWith("data:")) return null;
  const baseUrl = api.getBaseUrl().replace(/\/+$/, "");
  if (src.startsWith(`${baseUrl}/`)) {
    return src.slice(baseUrl.length);
  }
  if (src.startsWith("/")) {
    return src;
  }
  return null;
}

function SessionModelPreview({ session }: { readonly session: ActiveSession }) {
  const kernel = useOptionalKernel();
  const runtimeCtx = useOptionalRuntimeContext();
  const zoom = useRef<HTMLButtonElement>(null);
  const [inspectOpen, setInspectOpen] = useState(false);
  const [failedSrc, setFailedSrc] = useState<string | null>(null);

  const rawSrc = session.thumbnailUrl ?? undefined;
  const authPath = resolveAuthenticatedThumbPath(
    kernel?.api,
    rawSrc,
    Boolean(runtimeCtx?.authRequired),
  );
  const authenticatedBlob = useAuthenticatedBlobUrl(kernel?.api, authPath);
  const resolvedSrc = authPath ? (authenticatedBlob.url ?? undefined) : rawSrc;
  const canShowImage = Boolean(
    resolvedSrc && !authenticatedBlob.error && failedSrc !== resolvedSrc,
  );
  const label = session.name || "Untitled simulation";

  return (
    <div className="fm-session-preview" data-has-thumbnail={canShowImage}>
      {canShowImage ? (
        <>
          {/* eslint-disable @next/next/no-img-element */}
          <img
            alt={`3D structure preview for ${label}`}
            className="fm-session-preview__img"
            decoding="async"
            loading="eager"
            onError={() => setFailedSrc(resolvedSrc ?? null)}
            src={resolvedSrc}
          />
          {/* eslint-enable @next/next/no-img-element */}
          <button
            aria-label={`Inspect 3D preview of ${label}`}
            aria-haspopup="dialog"
            className="fm-session-preview__zoom"
            onClick={() => setInspectOpen(true)}
            ref={zoom}
            type="button"
          >
            <Maximize2 aria-hidden="true" size={16} />
          </button>
          <span className="fm-session-preview__caption">3D model preview</span>
        </>
      ) : (
        <div className="fm-session-preview__empty" role="img" aria-label={`No 3D preview for ${label}`}>
          <Box aria-hidden="true" size={32} />
          <span>No 3D geometry yet</span>
        </div>
      )}

      <Dialog open={inspectOpen && canShowImage} onOpenChange={setInspectOpen}>
        <DialogContent
          className="fm-home-dialog fm-study-preview"
          onCloseAutoFocus={(event) => {
            event.preventDefault();
            zoom.current?.focus();
          }}
        >
          <DialogHeader>
            <DialogTitle>{label}</DialogTitle>
            <DialogDescription>
              3D preview of the active simulation structure ({session.status}).
            </DialogDescription>
          </DialogHeader>
          <div className="fm-session-preview fm-session-preview--dialog">
            {/* eslint-disable @next/next/no-img-element */}
            <img
              alt={`Enlarged 3D structure preview for ${label}`}
              className="fm-session-preview__img"
              decoding="async"
              src={resolvedSrc}
            />
            {/* eslint-enable @next/next/no-img-element */}
          </div>
          <DialogFooter>
            <code className="fm-session-preview__id">{session.sessionId}</code>
            <Button onClick={() => setInspectOpen(false)} type="button" variant="primary">
              Done
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </div>
  );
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
    <div className="fm-active-sessions-wrap">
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
            {sessions.length > 1 ? (
              <span className="fm-active-sessions__count">{sessions.length}</span>
            ) : null}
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
        <SessionModelPreview session={session} />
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
                stop. Unsaved model changes stay in Home as a draft.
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

      {sessions.length > 1 ? (
        <div
          aria-label="All active simulations"
          className="fm-active-sessions__grid"
          data-active-session-grid=""
          role="group"
        >
          {sessions.map((item) => {
            const itemName = item.name || "Untitled simulation";
            const isSelected = item.sessionId === session.sessionId;
            return (
              <button
                aria-pressed={isSelected}
                className={cn(
                  "fm-active-session-card",
                  isSelected && "fm-active-session-card--selected",
                )}
                data-active-session-card={item.sessionId}
                key={item.sessionId}
                onClick={() => setSelectedId(item.sessionId)}
                onDoubleClick={() => onOpen(item.sessionId)}
                type="button"
              >
                <span className="fm-active-session-card__media">
                  <ProjectThumb
                    size="card"
                    src={item.thumbnailUrl ?? undefined}
                    status={sessionPillStatus(item.status)}
                  />
                  {item.current ? (
                    <span className="fm-active-session-card__current">Current</span>
                  ) : null}
                </span>
                <span className="fm-active-session-card__name" title={itemName}>
                  {itemName}
                </span>
                <span className="fm-active-session-card__foot">
                  <StatusPill
                    label={item.status}
                    title={item.status}
                    status={sessionPillStatus(item.status)}
                  />
                </span>
              </button>
            );
          })}
        </div>
      ) : null}
    </div>
  );
}
