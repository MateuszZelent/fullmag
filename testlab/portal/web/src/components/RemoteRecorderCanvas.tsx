import { useEffect, useRef } from "react";

export interface RemoteCanvasBoundingRect {
  readonly left: number;
  readonly top: number;
  readonly width: number;
  readonly height: number;
}

export interface RemoteModifierFlags {
  readonly altKey?: boolean;
  readonly ctrlKey?: boolean;
  readonly metaKey?: boolean;
  readonly shiftKey?: boolean;
}

export type RemoteCanvasInputEvent =
  | {
      readonly kind: "pointerdown" | "pointermove" | "pointerup";
      readonly x: number;
      readonly y: number;
      readonly button: number;
      readonly buttons: number;
      readonly clickCount: number;
      readonly altKey: boolean;
      readonly ctrlKey: boolean;
      readonly metaKey: boolean;
      readonly shiftKey: boolean;
    }
  | {
      readonly kind: "wheel";
      readonly x: number;
      readonly y: number;
      readonly deltaX: number;
      readonly deltaY: number;
      readonly altKey: boolean;
      readonly ctrlKey: boolean;
      readonly metaKey: boolean;
      readonly shiftKey: boolean;
    }
  | {
      readonly kind: "keydown" | "keyup";
      readonly key: string;
      readonly code: string;
      readonly altKey: boolean;
      readonly ctrlKey: boolean;
      readonly metaKey: boolean;
      readonly shiftKey: boolean;
    }
  | {
      readonly kind: "paste";
      readonly text: string;
    };

/**
 * Scales local browser client pointer coordinates onto the remote `runner-ui`
 * viewport (`1440x900` by default) with clamping to `[0..remoteWidth, 0..remoteHeight]`.
 */
export function computeRemoteCanvasViewportPoint(
  clientX: number,
  clientY: number,
  rect: RemoteCanvasBoundingRect,
  remoteWidth = 1440,
  remoteHeight = 900,
): { readonly x: number; readonly y: number } {
  const safeW = rect.width > 0 ? rect.width : remoteWidth;
  const safeH = rect.height > 0 ? rect.height : remoteHeight;
  const relX = ((clientX - rect.left) / safeW) * remoteWidth;
  const relY = ((clientY - rect.top) / safeH) * remoteHeight;
  const clampedX = Math.round(Math.max(0, Math.min(remoteWidth, relX)));
  const clampedY = Math.round(Math.max(0, Math.min(remoteHeight, relY)));
  return { x: clampedX, y: clampedY };
}

/**
 * Encodes CDP modifier bitmask (`Alt = 1`, `Ctrl = 2`, `Meta/Cmd = 4`, `Shift = 8`).
 */
export function encodeRemoteModifierMask(flags: RemoteModifierFlags): number {
  let mask = 0;
  if (flags.altKey) mask |= 1;
  if (flags.ctrlKey) mask |= 2;
  if (flags.metaKey) mask |= 4;
  if (flags.shiftKey) mask |= 8;
  return mask;
}

/**
 * Returns `true` whenever a pointer/click interaction carries `Ctrl`, `Meta`, or `Alt`
 * so `<RemoteRecorderCanvas>` calls `preventDefault()` + `stopPropagation()`, blocking
 * browser tab/context-menu shortcuts while forwarding the modifier click to `runner-ui` (Spec §3.1).
 */
export function shouldInterceptModifierPointerEvent(flags: {
  readonly ctrlKey?: boolean;
  readonly metaKey?: boolean;
  readonly altKey?: boolean;
}): boolean {
  return Boolean(flags.ctrlKey || flags.metaKey || flags.altKey);
}

export interface RemoteRecorderCanvasProps {
  readonly frameBase64Jpeg: string | null;
  readonly connected: boolean;
  readonly remoteWidth?: number;
  readonly remoteHeight?: number;
  readonly onSendInput: (event: RemoteCanvasInputEvent) => void;
  readonly onAckFrame: () => void;
}

export function RemoteRecorderCanvas(props: RemoteRecorderCanvasProps) {
  const {
    frameBase64Jpeg,
    connected,
    remoteWidth = 1440,
    remoteHeight = 900,
    onSendInput,
    onAckFrame,
  } = props;

  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const onAckFrameRef = useRef(onAckFrame);
  onAckFrameRef.current = onAckFrame;

  useEffect(() => {
    if (!frameBase64Jpeg) return;
    const canvas = canvasRef.current;
    if (!canvas) return;

    let cancelled = false;
    const img = new Image();
    img.onload = () => {
      if (cancelled) return;
      const ctx = canvas.getContext("2d");
      if (ctx) {
        ctx.drawImage(img, 0, 0, remoteWidth, remoteHeight);
      }
      onAckFrameRef.current();
    };
    img.onerror = () => {
      if (!cancelled) {
        onAckFrameRef.current();
      }
    };
    img.src = `data:image/jpeg;base64,${frameBase64Jpeg}`;
    return () => {
      cancelled = true;
    };
  }, [frameBase64Jpeg, remoteWidth, remoteHeight]);

  const forwardPointer = (
    kind: "pointerdown" | "pointermove" | "pointerup",
    e: React.PointerEvent<HTMLCanvasElement>,
  ) => {
    if (shouldInterceptModifierPointerEvent(e)) {
      e.preventDefault();
      e.stopPropagation();
    }
    if (kind === "pointerdown") {
      e.currentTarget.focus();
    }
    const rect = e.currentTarget.getBoundingClientRect();
    const pt = computeRemoteCanvasViewportPoint(
      e.clientX,
      e.clientY,
      rect,
      remoteWidth,
      remoteHeight,
    );
    onSendInput({
      kind,
      x: pt.x,
      y: pt.y,
      button: e.button,
      buttons: e.buttons,
      clickCount: e.detail > 0 ? e.detail : 1,
      altKey: e.altKey,
      ctrlKey: e.ctrlKey,
      metaKey: e.metaKey,
      shiftKey: e.shiftKey,
    });
  };

  return (
    <div
      className="tl-surface-card"
      data-testid="remote-recorder-canvas-shell"
      style={{
        flex: "1 1 640px",
        minWidth: 0,
        marginBottom: 0,
        padding: 10,
        display: "flex",
        flexDirection: "column",
        gap: 8,
      }}
    >
      <div
        style={{
          display: "flex",
          alignItems: "center",
          justifyContent: "space-between",
          gap: 8,
          fontSize: 12,
        }}
      >
        <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
          <strong>Zdalny strumień Control Room (Mode B)</strong>
          <span className="tl-pill tl-pill--mono">
            {remoteWidth}×{remoteHeight} · JPEG q=82
          </span>
        </div>
        <span className={connected ? "tl-pill tl-pill--ok" : "tl-pill tl-pill--warn"}>
          {connected ? "Połączono z tunelem WSS" : "Oczekiwanie na tunel runner-ui…"}
        </span>
      </div>

      <div
        style={{
          position: "relative",
          width: "100%",
          aspectRatio: `${remoteWidth} / ${remoteHeight}`,
          background: "var(--fm-section-bg)",
          borderRadius: 8,
          border: "1px solid var(--fm-border-subtle)",
          overflow: "hidden",
        }}
      >
        <canvas
          ref={canvasRef}
          width={remoteWidth}
          height={remoteHeight}
          tabIndex={0}
          aria-label={`Zdalne okno Control Room ${remoteWidth} na ${remoteHeight} pikseli`}
          data-testid="remote-recorder-canvas"
          style={{
            width: "100%",
            height: "100%",
            display: "block",
            cursor: "crosshair",
            outline: "none",
          }}
          onContextMenu={(e) => {
            e.preventDefault();
            e.stopPropagation();
          }}
          onClick={(e) => {
            if (shouldInterceptModifierPointerEvent(e)) {
              e.preventDefault();
              e.stopPropagation();
            }
          }}
          onPointerDown={(e) => forwardPointer("pointerdown", e)}
          onPointerMove={(e) => forwardPointer("pointermove", e)}
          onPointerUp={(e) => forwardPointer("pointerup", e)}
          onWheel={(e) => {
            if (shouldInterceptModifierPointerEvent(e)) {
              e.preventDefault();
              e.stopPropagation();
            }
            const rect = e.currentTarget.getBoundingClientRect();
            const pt = computeRemoteCanvasViewportPoint(
              e.clientX,
              e.clientY,
              rect,
              remoteWidth,
              remoteHeight,
            );
            onSendInput({
              kind: "wheel",
              x: pt.x,
              y: pt.y,
              deltaX: e.deltaX,
              deltaY: e.deltaY,
              altKey: e.altKey,
              ctrlKey: e.ctrlKey,
              metaKey: e.metaKey,
              shiftKey: e.shiftKey,
            });
          }}
          onKeyDown={(e) => {
            e.preventDefault();
            e.stopPropagation();
            onSendInput({
              kind: "keydown",
              key: e.key,
              code: e.code,
              altKey: e.altKey,
              ctrlKey: e.ctrlKey,
              metaKey: e.metaKey,
              shiftKey: e.shiftKey,
            });
          }}
          onKeyUp={(e) => {
            e.preventDefault();
            e.stopPropagation();
            onSendInput({
              kind: "keyup",
              key: e.key,
              code: e.code,
              altKey: e.altKey,
              ctrlKey: e.ctrlKey,
              metaKey: e.metaKey,
              shiftKey: e.shiftKey,
            });
          }}
          onPaste={(e) => {
            const pasted = e.clipboardData?.getData("text/plain") ?? "";
            if (pasted) {
              e.preventDefault();
              onSendInput({ kind: "paste", text: pasted });
            }
          }}
        />
        {!frameBase64Jpeg ? (
          <div
            role="status"
            style={{
              position: "absolute",
              inset: 0,
              display: "flex",
              alignItems: "center",
              justifyContent: "center",
              padding: 16,
              textAlign: "center",
              fontSize: 13,
              color: "var(--fm-text-secondary)",
              pointerEvents: "none",
            }}
          >
            {connected
              ? "Tunel aktywny — oczekiwanie na pierwszą klatkę CDP Page.startScreencast…"
              : "Przygotowywanie izolowanego slotu Control Room (1440×900) i oczekiwanie na połączenie runner-ui…"}
          </div>
        ) : null}
      </div>
    </div>
  );
}
