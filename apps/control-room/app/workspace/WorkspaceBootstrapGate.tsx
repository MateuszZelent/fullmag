"use client";

import { useCallback, useEffect, useState, type ComponentType } from "react";

import { SessionAssembly } from "@/kernel/layout/SessionAssembly";
import { isEmbeddedInstanceTab, useEmbeddedInstanceTab } from "@/kernel/layout/instanceTabs";
import {
  isDesktopSplashHosted,
  startupSplashBridge,
  useDesktopSplashHosted,
  useStartupSplashState,
} from "@/kernel/layout/startupSplashBridge";
import { revealDesktopWindow } from "@/kernel/runtime/useDesktopWindow";
import { Button } from "@/shared/ui/Button";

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
  const embedded = useEmbeddedInstanceTab();
  const desktopSplash = useDesktopSplashHosted();
  const bypassInlineSplash = embedded || desktopSplash;
  const [AppRoot, setAppRoot] = useState<ComponentType | null>(null);
  const [loadAttempt, setLoadAttempt] = useState(0);

  const retryLoad = useCallback(() => {
    setLoadAttempt((attempt) => attempt + 1);
  }, []);

  useEffect(() => {
    const unmount = startupSplashBridge.mountHost();
    if (isEmbeddedInstanceTab() || isDesktopSplashHosted()) {
      startupSplashBridge.markPresented();
    }
    return unmount;
  }, []);

  useEffect(() => {
    let cancelled = false;
    void (async () => {
      if (!isEmbeddedInstanceTab() && !isDesktopSplashHosted()) {
        await waitForSplashFirstFrame(400);
      }
      if (cancelled) return;
      try {
        const mod = await import("./WorkspaceAppRoot");
        if (!cancelled) {
          setAppRoot(() => mod.default);
        }
      } catch {
        if (!cancelled) {
          startupSplashBridge.publishBootstrapError(retryLoad);
          if (isDesktopSplashHosted()) {
            void revealDesktopWindow();
          }
        }
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [loadAttempt, retryLoad]);

  return (
    <div className="fm-startup-root">
      {/* The native splash may already be closed on reload or after its timeout.
          Keep a server-rendered status available until the application loads. */}
      {!AppRoot && !splash.error && (
        <p className="fm-desktop-startup-status" role="status">Loading Control Room…</p>
      )}
      {splash.visible && !bypassInlineSplash && (
        <SessionAssembly
          target={splash.target}
          checking={splash.checking}
          collectionReady={splash.collectionReady}
          error={splash.error}
          onRetry={splash.onRetry}
          onPresented={startupSplashBridge.markPresented}
        />
      )}
      <div className="fm-startup-app" inert={(splash.visible && !bypassInlineSplash) || undefined}>
        {AppRoot ? <AppRoot /> : (embedded || (desktopSplash && splash.error)) ? (
          <div
            className="grid h-full place-content-center gap-3 p-8 text-center"
            role={splash.error ? "alert" : "status"}
          >
            <p>{splash.error ? "Couldn’t open the instance" : "Connecting to instance"}</p>
            {splash.error && <Button type="button" onClick={retryLoad}>Retry</Button>}
          </div>
        ) : null}
      </div>
    </div>
  );
}
