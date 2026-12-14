"use client";

import { useId, useState, type FormEvent } from "react";
import { Eye, EyeOff, KeyRound, Lock, Server } from "lucide-react";

import { Button } from "@/shared/ui/Button";
import { Input } from "@/shared/ui/Input";

import type {
  ResolvedRuntimeContext,
  RuntimeContextController,
} from "./runtimeContext";

export interface RemoteAuthGateProps {
  readonly controller: RuntimeContextController;
  readonly context: ResolvedRuntimeContext;
}

/**
 * Same-origin authentication gate rendered when a remote Fullmag server serves
 * the Control Room UI with `auth_required: true` and no verified tab token is
 * present in `sessionStorage`.
 */
export function RemoteAuthGate({ controller, context }: RemoteAuthGateProps) {
  const [token, setToken] = useState("");
  const [revealToken, setRevealToken] = useState(false);
  const [submitting, setSubmitting] = useState(false);
  const inputId = useId();
  const errorId = useId();

  const busy = submitting || context.status === "loading";
  const modeLabel =
    context.serverMode === "remote-controlled"
      ? "Remote Controlled"
      : context.serverMode === "remote"
        ? "Remote Server"
        : "Protected Server";

  const handleSubmit = async (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    if (busy) return;
    setSubmitting(true);
    try {
      const ok = await controller.signInWithToken(token);
      if (ok) {
        setToken("");
      }
    } finally {
      setSubmitting(false);
    }
  };

  return (
    <div
      data-slot="remote-auth-gate"
      role="main"
      style={{
        alignItems: "center",
        background: "var(--fm-surface-canvas, #0b0f17)",
        color: "var(--fm-text-primary, #e5e7eb)",
        display: "flex",
        inset: 0,
        justifyContent: "center",
        padding: "24px",
        position: "fixed",
        zIndex: 9000,
      }}
    >
      <div
        style={{
          backdropFilter: "blur(16px)",
          background: "var(--fm-surface-elevated, rgba(17, 24, 39, 0.92))",
          border: "1px solid var(--fm-border-subtle, rgba(255, 255, 255, 0.12))",
          borderRadius: "14px",
          boxShadow: "0 20px 60px rgba(0, 0, 0, 0.45)",
          maxWidth: "420px",
          padding: "28px",
          width: "100%",
        }}
      >
        <div
          style={{
            alignItems: "center",
            display: "flex",
            gap: "12px",
            marginBottom: "16px",
          }}
        >
          <div
            aria-hidden="true"
            style={{
              alignItems: "center",
              background: "var(--fm-accent-soft, rgba(59, 130, 246, 0.16))",
              borderRadius: "10px",
              color: "var(--fm-accent, #60a5fa)",
              display: "flex",
              height: "40px",
              justifyContent: "center",
              width: "40px",
            }}
          >
            <Lock size={20} />
          </div>
          <div>
            <h1
              style={{
                fontSize: "16px",
                fontWeight: 600,
                lineHeight: 1.3,
                margin: 0,
              }}
            >
              Sign in to Fullmag Server
            </h1>
            <div
              style={{
                alignItems: "center",
                color: "var(--fm-text-secondary, #9ca3af)",
                display: "flex",
                fontSize: "12px",
                gap: "6px",
                marginTop: "2px",
              }}
            >
              <Server size={12} aria-hidden="true" />
              <span>{modeLabel}</span>
            </div>
          </div>
        </div>

        <p
          style={{
            color: "var(--fm-text-secondary, #9ca3af)",
            fontSize: "13px",
            lineHeight: 1.5,
            margin: "0 0 18px",
          }}
        >
          This Fullmag server requires an API access token. Your token is kept
          only in this browser tab&apos;s session storage and is cleared when the
          tab closes.
        </p>

        <form onSubmit={(event) => void handleSubmit(event)} noValidate>
          <label
            htmlFor={inputId}
            style={{
              display: "block",
              fontSize: "12px",
              fontWeight: 500,
              marginBottom: "6px",
            }}
          >
            API Access Token
          </label>
          <div style={{ alignItems: "center", display: "flex", gap: "8px" }}>
            <Input
              aria-describedby={context.authError ? errorId : undefined}
              aria-invalid={context.authError ? true : undefined}
              autoComplete="current-password"
              autoFocus
              disabled={busy}
              id={inputId}
              name="fullmag-api-token"
              onChange={(event) => setToken(event.target.value)}
              placeholder="Paste server Bearer token…"
              style={{ flex: 1 }}
              type={revealToken ? "text" : "password"}
              value={token}
            />
            <Button
              aria-label={revealToken ? "Hide access token" : "Show access token"}
              disabled={busy}
              onClick={() => setRevealToken((previous) => !previous)}
              size="icon"
              type="button"
              variant="ghost"
            >
              {revealToken ? <EyeOff size={15} /> : <Eye size={15} />}
            </Button>
          </div>

          {context.authError ? (
            <div
              id={errorId}
              role="alert"
              style={{
                background: "rgba(239, 68, 68, 0.12)",
                border: "1px solid rgba(239, 68, 68, 0.35)",
                borderRadius: "8px",
                color: "var(--fm-danger, #f87171)",
                fontSize: "12px",
                lineHeight: 1.4,
                marginTop: "12px",
                padding: "8px 10px",
              }}
            >
              {context.authError}
            </div>
          ) : null}

          <div
            style={{
              display: "flex",
              justifyContent: "flex-end",
              marginTop: "18px",
            }}
          >
            <Button
              disabled={busy || token.trim().length === 0}
              type="submit"
              variant="primary"
            >
              <KeyRound size={14} aria-hidden="true" />
              <span>{busy ? "Verifying…" : "Sign In"}</span>
            </Button>
          </div>
        </form>
      </div>
    </div>
  );
}
