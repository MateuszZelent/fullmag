"use client";

import { useEffect, useRef } from "react";

import { captureRegisteredViewport3DThumbnail } from "@/modules/viewport-3d/public";

import { SESSIONS_PATH } from "../api/apiPaths";
import type { LiveStatusResource } from "../api/apiTypes";
import { useHomeViewOpen } from "../layout/homeView";
import type { ResourceResult } from "../resources/resourceTypes";
import {
  sessionRequestScopeKey,
  type SessionResourceIdentity,
} from "../resources/sessionResourceIdentity";
import { useSessionStatusSelector } from "../resources/useSessionStatus";
import type { KernelApi } from "../types";

/** Debounce after a geometry/mesh/field/display revision change before capturing. */
export const SESSION_THUMBNAIL_DEBOUNCE_MS = 900;

interface ThumbnailRevisionKey {
  readonly sessionKey: string;
  readonly revisionToken: string;
}

function selectThumbnailRevision(
  status: ResourceResult<LiveStatusResource>,
): ThumbnailRevisionKey | null {
  const data = status.data;
  if (!data) return null;
  const sessionId = data.session?.session_id?.trim();
  const sessionEpoch = data.session?.session_epoch?.trim();
  if (!sessionId || !sessionEpoch) return null;
  const resources = data.resources;
  const token = [
    resources?.scene_revision ?? 0,
    resources?.mesh_revision ?? 0,
    resources?.topology_revision ?? 0,
    resources?.field_revision ?? 0,
    resources?.display_revision ?? 0,
  ].join(":");
  return {
    sessionKey: `${sessionId}\u0000${sessionEpoch}`,
    revisionToken: token,
  };
}

function thumbnailRevisionEqual(
  left: ThumbnailRevisionKey | null,
  right: ThumbnailRevisionKey | null,
): boolean {
  if (left === right) return true;
  if (!left || !right) return false;
  return left.sessionKey === right.sessionKey && left.revisionToken === right.revisionToken;
}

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
 * polling, idle redraws, or `preserveDrawingBuffer`:
 *  1. Debounced capture after scene/mesh/topology/field/display revisions change.
 *  2. Immediate capture when opening Home (`homeOpen: false -> true`) so the
 *     thumbnail matches the view the user just left.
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
  const observation = useSessionStatusSelector(selectThumbnailRevision, {
    isEqual: thumbnailRevisionEqual,
  });

  const sessionKey = `${sessionIdentity.sessionId}\u0000${sessionIdentity.sessionEpoch}`;
  const scopeKey = sessionRequestScopeKey(sessionIdentity);
  const activeSessionKeyRef = useRef(sessionKey);
  const inFlightRef = useRef(false);
  const lastUploadedFingerprintRef = useRef<Map<string, string>>(new Map());
  const timerRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  useEffect(() => {
    activeSessionKeyRef.current = sessionKey;
    return () => {
      if (timerRef.current !== null) {
        clearTimeout(timerRef.current);
        timerRef.current = null;
      }
    };
  }, [sessionKey]);

  const uploadCurrentView = useRef(async (targetKey: string, targetScopeKey: string | null) => {
    if (inFlightRef.current) return;
    const uploadThumbnail = kernel.api?.sessions?.uploadThumbnail;
    if (typeof uploadThumbnail !== "function") return;
    if (activeSessionKeyRef.current !== targetKey) return;

    inFlightRef.current = true;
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
      kernel.resources.invalidate(SESSIONS_PATH, `thumbnail-updated:${Date.now()}`);
    } catch {
      // Best-effort preview capture must never disrupt simulation authoring or solving.
    } finally {
      inFlightRef.current = false;
    }
  });

  useEffect(() => {
    uploadCurrentView.current = async (targetKey: string, targetScopeKey: string | null) => {
      if (inFlightRef.current) return;
      const uploadThumbnail = kernel.api?.sessions?.uploadThumbnail;
      if (typeof uploadThumbnail !== "function") return;
      if (activeSessionKeyRef.current !== targetKey) return;

      inFlightRef.current = true;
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
        kernel.resources.invalidate(SESSIONS_PATH, `thumbnail-updated:${Date.now()}`);
      } catch {
        // Best-effort preview capture must never disrupt simulation authoring or solving.
      } finally {
        inFlightRef.current = false;
      }
    };
  }, [kernel]);

  // 1. Immediate capture when leaving the 3D viewport for Home.
  useEffect(() => {
    const wasOpen = prevHomeOpenRef.current;
    prevHomeOpenRef.current = homeOpen;
    if (!wasOpen && homeOpen) {
      if (timerRef.current !== null) {
        clearTimeout(timerRef.current);
        timerRef.current = null;
      }
      void uploadCurrentView.current(sessionKey, scopeKey);
    }
  }, [homeOpen, scopeKey, sessionKey]);

  // 2. Debounced capture after scene/mesh/topology/field/display revisions change.
  const revisionToken =
    observation?.sessionKey === sessionKey ? observation.revisionToken : null;
  useEffect(() => {
    if (!revisionToken || homeOpen) return;
    if (typeof document !== "undefined" && document.visibilityState === "hidden") {
      return;
    }
    if (timerRef.current !== null) {
      clearTimeout(timerRef.current);
    }
    timerRef.current = setTimeout(() => {
      timerRef.current = null;
      if (typeof document !== "undefined" && document.visibilityState === "hidden") {
        return;
      }
      void uploadCurrentView.current(sessionKey, scopeKey);
    }, SESSION_THUMBNAIL_DEBOUNCE_MS);

    return () => {
      if (timerRef.current !== null) {
        clearTimeout(timerRef.current);
        timerRef.current = null;
      }
    };
  }, [homeOpen, revisionToken, scopeKey, sessionKey]);

  return null;
}
