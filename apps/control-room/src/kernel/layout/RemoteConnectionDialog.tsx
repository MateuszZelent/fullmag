"use client";

import { useEffect, useId, useRef, useState } from "react";
import {
  ArrowLeft,
  Check,
  Copy,
  ExternalLink,
  Globe,
  Unplug,
  X,
} from "lucide-react";

import {
  formatRemoteAuthSummary,
} from "@/kernel/remote/RemoteBackendContext";
import {
  remoteBackends,
  resolveRemoteBackendViewMode,
  type RemoteBackendConnection,
} from "@/kernel/remote/remoteBackends";
import { useOptionalRuntimeContext } from "@/kernel/runtime/useRuntimeContext";
import { Button } from "@/shared/ui/Button";
import {
  Dialog,
  DialogClose,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/shared/ui/Dialog";

export interface RemoteConnectionControlProps {
  readonly connection: RemoteBackendConnection;
  readonly variant: "header" | "lobby";
}

function isSafeHttpUrl(rawUrl: string): boolean {
  try {
    const parsed = new URL(rawUrl);
    return parsed.protocol === "http:" || parsed.protocol === "https:";
  } catch {
    return false;
  }
}

export function RemoteConnectionControl({
  connection,
  variant,
}: RemoteConnectionControlProps) {
  const [open, setOpen] = useState(false);
  const [copiedField, setCopiedField] = useState<"session" | "url" | null>(null);
  const copyTimerRef = useRef<number | null>(null);
  const descriptionId = useId();
  const runtimeContext = useOptionalRuntimeContext();

  useEffect(() => {
    return () => {
      if (copyTimerRef.current !== null) {
        window.clearTimeout(copyTimerRef.current);
      }
    };
  }, []);

  const viewMode = resolveRemoteBackendViewMode(connection);
  const authSummary = formatRemoteAuthSummary(connection);
  const providerLabel =
    connection.kind === "microlab" ? "PCSS MicroLab" : "Direct HTTP/HTTPS";
  const viewModeSummary =
    viewMode === "live-session"
      ? "Live simulation"
      : viewMode === "project-workspace"
        ? "Read-only project"
        : "Session lobby";
  const safeExternalHref = isSafeHttpUrl(connection.baseUrl)
    ? connection.baseUrl
    : null;

  const copyText = async (field: "session" | "url", value: string) => {
    try {
      if (typeof navigator !== "undefined" && navigator.clipboard?.writeText) {
        await navigator.clipboard.writeText(value);
      } else {
        return;
      }
      setCopiedField(field);
      if (copyTimerRef.current !== null) {
        window.clearTimeout(copyTimerRef.current);
      }
      copyTimerRef.current = window.setTimeout(() => {
        setCopiedField((current) => (current === field ? null : current));
      }, 2_000);
    } catch {
      // Clipboard write may be blocked by browser permissions.
    }
  };

  return (
    <>
      {variant === "header" ? (
        <button
          aria-expanded={open}
          aria-haspopup="dialog"
          aria-label={`Remote — ${connection.label} connection details`}
          className="fm-header__remote-trigger"
          data-remote-connection-trigger="true"
          data-remote-kind={connection.kind}
          title={`${connection.label} · ${connection.baseUrl} — Remote connection details`}
          type="button"
          onClick={() => setOpen(true)}
        >
          <span aria-hidden="true" className="fm-header__remote-dot" />
          <Globe
            aria-hidden="true"
            className="fm-header__remote-icon"
            size={13}
          />
          <span className="fm-header__remote-label">Remote</span>
        </button>
      ) : (
        <Button
          aria-expanded={open}
          aria-haspopup="dialog"
          data-remote-connection-trigger="true"
          size="sm"
          type="button"
          variant="secondary"
          onClick={() => setOpen(true)}
        >
          <Globe aria-hidden="true" size={13} />
          Connection
        </Button>
      )}

      <Dialog open={open} onOpenChange={setOpen}>
        <DialogContent
          aria-describedby={descriptionId}
          className="fm-remote-connection-dialog"
        >
          <DialogHeader className="fm-remote-connection-dialog__header">
            <div className="fm-remote-connection-dialog__header-row">
              <div className="fm-remote-connection-dialog__title-wrap">
                <span
                  aria-hidden="true"
                  className="fm-remote-connection-dialog__badge-icon"
                >
                  <Globe size={16} />
                </span>
                <div className="fm-remote-connection-dialog__heading">
                  <DialogTitle>{connection.label}</DialogTitle>
                  <DialogDescription id={descriptionId}>
                    {providerLabel} · {viewModeSummary}
                  </DialogDescription>
                </div>
              </div>
              <DialogClose asChild>
                <Button
                  aria-label="Close"
                  size="icon"
                  type="button"
                  variant="ghost"
                  onClick={() => setOpen(false)}
                >
                  <X aria-hidden="true" size={15} />
                </Button>
              </DialogClose>
            </div>
          </DialogHeader>

          <div className="fm-dialog__body fm-remote-connection-dialog__body">
            <section
              aria-label="Remote endpoint"
              className="fm-remote-connection-dialog__link-card"
            >
              <div className="fm-remote-connection-dialog__link-label">
                Remote endpoint
              </div>
              <code className="fm-remote-connection-dialog__link-url">
                {connection.baseUrl}
              </code>
              <div className="fm-remote-connection-dialog__link-actions">
                <Button
                  data-remote-modal-action="copy-url"
                  size="sm"
                  type="button"
                  variant="secondary"
                  onClick={() => void copyText("url", connection.baseUrl)}
                >
                  {copiedField === "url" ? (
                    <>
                      <Check aria-hidden="true" size={13} />
                      Copied
                    </>
                  ) : (
                    <>
                      <Copy aria-hidden="true" size={13} />
                      Copy link
                    </>
                  )}
                </Button>
                {safeExternalHref ? (
                  <a
                    className="fm-button fm-button--ghost fm-button--sm"
                    data-remote-modal-action="open-url"
                    href={safeExternalHref}
                    rel="noopener noreferrer"
                    target="_blank"
                  >
                    <ExternalLink aria-hidden="true" size={13} />
                    Open link
                  </a>
                ) : null}
                <span
                  aria-live="polite"
                  className="fm-remote-connection-dialog__copy-status"
                  role="status"
                >
                  {copiedField === "url"
                    ? "Endpoint link copied to clipboard."
                    : copiedField === "session"
                      ? "Session ID copied to clipboard."
                      : ""}
                </span>
              </div>
            </section>

            <dl className="fm-dialog__details">
              <div className="fm-dialog__details-row">
                <dt className="fm-dialog__details-label">Provider</dt>
                <dd className="fm-dialog__details-value">{providerLabel}</dd>
              </div>
              <div className="fm-dialog__details-row">
                <dt className="fm-dialog__details-label">Authentication</dt>
                <dd className="fm-dialog__details-value">{authSummary}</dd>
              </div>
              <div className="fm-dialog__details-row">
                <dt className="fm-dialog__details-label">
                  {viewMode === "project-workspace" ? "Project" : "Session"}
                </dt>
                <dd className="fm-dialog__details-value">
                  {viewMode === "live-session" && connection.activeSessionId ? (
                    <span className="fm-remote-connection-dialog__session-row">
                      <span>{connection.activeSessionId}</span>
                      <Button
                        aria-label="Copy remote session ID"
                        className="fm-remote-connection-dialog__inline-copy"
                        data-remote-modal-action="copy-session-id"
                        size="icon"
                        type="button"
                        variant="ghost"
                        onClick={() =>
                          void copyText("session", connection.activeSessionId!)
                        }
                      >
                        {copiedField === "session" ? (
                          <Check aria-hidden="true" size={12} />
                        ) : (
                          <Copy aria-hidden="true" size={12} />
                        )}
                      </Button>
                    </span>
                  ) : viewMode === "project-workspace" &&
                    connection.activeProjectPath ? (
                    connection.activeProjectPath
                  ) : (
                    "Lobby (no simulation attached)"
                  )}
                </dd>
              </div>
              {runtimeContext && runtimeContext.status === "ready" ? (
                <div className="fm-dialog__details-row">
                  <dt className="fm-dialog__details-label">Server</dt>
                  <dd className="fm-dialog__details-value">
                    {[
                      runtimeContext.serverMode,
                      runtimeContext.hostname,
                      runtimeContext.dataRoot
                        ? `root: ${runtimeContext.dataRoot}`
                        : null,
                    ]
                      .filter(Boolean)
                      .join(" · ")}
                  </dd>
                </div>
              ) : null}
            </dl>
          </div>

          <DialogFooter className="fm-remote-connection-dialog__footer">
            <div className="fm-remote-connection-dialog__footer-start">
              {viewMode !== "lobby" ? (
                <Button
                  data-remote-modal-action="return-to-lobby"
                  size="sm"
                  type="button"
                  variant="secondary"
                  onClick={() => {
                    setOpen(false);
                    remoteBackends.returnToLobby(connection.id);
                  }}
                >
                  <ArrowLeft aria-hidden="true" size={13} />
                  {viewMode === "live-session"
                    ? "Remote sessions"
                    : "Back to lobby"}
                </Button>
              ) : null}
            </div>
            <div className="fm-remote-connection-dialog__footer-end">
              <Button
                data-remote-modal-action="disconnect"
                size="sm"
                type="button"
                variant="danger"
                onClick={() => {
                  setOpen(false);
                  remoteBackends.remove(connection.id);
                }}
              >
                <Unplug aria-hidden="true" size={13} />
                Disconnect
              </Button>
              <DialogClose asChild>
                <Button
                  data-remote-modal-action="close"
                  size="sm"
                  type="button"
                  variant="secondary"
                  onClick={() => setOpen(false)}
                >
                  Close
                </Button>
              </DialogClose>
            </div>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </>
  );
}
