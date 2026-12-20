"use client";

import { useCallback, useEffect, useState, type ComponentType } from "react";

import { SessionAssembly } from "@/kernel/layout/SessionAssembly";
import {
  startupSplashBridge,
  useStartupSplashState,
} from "@/kernel/layout/startupSplashBridge";

interface GlobalSplashHandle {
  whenFirstFramePresented?: (timeoutMs?: number) => Promise<void>;
}

function getGlobalSplash(): GlobalSplashHandle | undefined {
  if (typeof window === "undefined") return undefined;
  return (window as Window & { __FULLMAG_SPLASH__?: GlobalSplashHandle }).__FULLMAG_SPLASH__;
}

/**
 * Wait until the startup OffscreenCanvas Worker has actually presented frame 0
 * to the compositor (or a short safety bound elapses) before downloading the
 * heavy WorkspaceAppRoot chunk.
 */
async function waitForSplashFirstFrame(maxWaitMs = 400): Promise<void> {
  if (typeof window === "undefined") return;
  const existing = getGlobalSplash();
  if (existing?.whenFirstFramePresented) {
    await existing.whenFirstFramePresented(maxWaitMs);
    return;
  }
  await new Promise<void>((resolve) => {
    let settled = false;
    const finish = () => {
      if (settled) return;
      settled = true;
      window.removeEventListener("fullmag:splash-ready", onReady);
      clearTimeout(timer);
      resolve();
    };
    const onReady = () => {
      const handle = getGlobalSplash();
      if (handle?.whenFirstFramePresented) {
        void handle.whenFirstFramePresented(maxWaitMs).then(finish);
      } else {
        finish();
      }
    };
    const timer = window.setTimeout(finish, Math.min(maxWaitMs, 250));
    window.addEventListener("fullmag:splash-ready", onReady, { once: true });
  });
}

export function WorkspaceBootstrapGate() {
  const splash = useStartupSplashState();
  const [AppRoot, setAppRoot] = useState<ComponentType | null>(null);
  const [loadAttempt, setLoadAttempt] = useState(0);

  const retryLoad = useCallback(() => {
    setLoadAttempt((attempt) => attempt + 1);
  }, []);

  useEffect(() => {
    return startupSplashBridge.mountHost();
  }, []);

  useEffect(() => {
    let cancelled = false;
    void (async () => {
      await waitForSplashFirstFrame(400);
      if (cancelled) return;
      try {
        const mod = await import("./WorkspaceAppRoot");
        if (!cancelled) {
          setAppRoot(() => mod.default);
        }
      } catch {
        if (!cancelled) {
          startupSplashBridge.publishBootstrapError(retryLoad);
        }
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [loadAttempt, retryLoad]);

  return (
    <div className="fm-startup-root">
      {splash.visible && (
        <SessionAssembly
          target={splash.target}
          checking={splash.checking}
          collectionReady={splash.collectionReady}
          error={splash.error}
          onRetry={splash.onRetry}
          onPresented={startupSplashBridge.markPresented}
        />
      )}
      <div className="fm-startup-app" inert={splash.visible || undefined}>
        {AppRoot ? <AppRoot /> : null}
      </div>
    </div>
  );
}
