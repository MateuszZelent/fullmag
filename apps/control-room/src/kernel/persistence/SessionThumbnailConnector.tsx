"use client";

import { useEffect, useRef } from "react";

import { captureRegisteredViewport3DThumbnail } from "@/modules/viewport-3d/public";

import { SESSIONS_PATH } from "../api/apiPaths";
import { useHomeViewOpen } from "../layout/homeView";
import {
  sessionRequestScopeKey,
  type SessionResourceIdentity,
} from "../resources/sessionResourceIdentity";
import type { KernelApi } from "../types";

/** Fast, collision-resistant content fingerprint so identical PNG frames are never re-uploaded. */
function fingerprintBase64(pngBase64: string): string {
  const len = pngBase64.length;
  let hash = 2166136261;
  const step = Math.max(1, Math.floor(len / 512));
  for (let i = 0; i < len; i += step) {
    hash ^= pngBase64.charCodeAt(i);
    hash = Math.imul(hash, 16777619);
  }
  return `${len}:${(hash >>> 0).toString(16)}`;
}

/**
 * Captures the mounted 3D WebGL viewport for Home session thumbnails without
 * polling, idle redraws, `preserveDrawingBuffer`, or background workspace writes:
 * captures only when opening Home (`homeOpen: false -> true`) so the thumbnail
 * matches the view the user just left while leaving workspace request budgets
 * untouched. Sessions not yet opened in Home are lazily software-rendered by the
 * backend `GET /v2/sessions/{id}/thumbnail` endpoint.
 */
export function SessionThumbnailConnector({
  kernel,
  sessionIdentity,
}: {
  readonly kernel: KernelApi;
  readonly sessionIdentity: SessionResourceIdentity;
}) {
  const homeOpen = useHomeViewOpen();
  const prevHomeOpenRef = useRef(homeOpen);
  const kernelRef = useRef(kernel);

  const sessionKey = `${sessionIdentity.sessionId}\u0000${sessionIdentity.sessionEpoch}`;
  const scopeKey = sessionRequestScopeKey(sessionIdentity);
  const activeSessionKeyRef = useRef(sessionKey);
  const inFlightRef = useRef(false);
  const lastUploadedFingerprintRef = useRef<Map<string, string>>(new Map());

  useEffect(() => {
    kernelRef.current = kernel;
  }, [kernel]);

  useEffect(() => {
    activeSessionKeyRef.current = sessionKey;
  }, [sessionKey]);

  useEffect(() => {
    const wasOpen = prevHomeOpenRef.current;
    prevHomeOpenRef.current = homeOpen;
    if (wasOpen || !homeOpen) return;

    const targetKey = sessionKey;
    const targetScopeKey = scopeKey;
    if (inFlightRef.current) return;
    const currentKernel = kernelRef.current;
    const uploadThumbnail = currentKernel.api?.sessions?.uploadThumbnail;
    if (typeof uploadThumbnail !== "function") return;
    if (activeSessionKeyRef.current !== targetKey) return;

    inFlightRef.current = true;
    void (async () => {
      try {
        const thumbnail = await captureRegisteredViewport3DThumbnail();
        if (!thumbnail || activeSessionKeyRef.current !== targetKey) return;

        const fingerprint = fingerprintBase64(thumbnail.pngBase64);
        if (lastUploadedFingerprintRef.current.get(targetKey) === fingerprint) {
          return;
        }

        await uploadThumbnail(
          {
            png_base64: thumbnail.pngBase64,
            colouring: thumbnail.colouring,
          },
          targetScopeKey ? { sessionScopeKey: targetScopeKey } : undefined,
        );

        if (activeSessionKeyRef.current !== targetKey) return;
        lastUploadedFingerprintRef.current.set(targetKey, fingerprint);
        kernelRef.current.resources.invalidate(SESSIONS_PATH, `thumbnail-updated:${Date.now()}`);
      } catch {
        // Best-effort preview capture must never disrupt simulation authoring or solving.
      } finally {
        inFlightRef.current = false;
      }
    })();
  }, [homeOpen, scopeKey, sessionKey]);

  return null;
}
