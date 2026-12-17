"use client";

import { useEffect, useState } from "react";

import { tauriInvoke } from "../persistence/ProjectDocumentController";

export type WindowAction = "minimize" | "toggle-maximize" | "close" | "start-dragging";

interface DesktopWindow {
  readonly maximized: boolean;
  readonly error: boolean;
  readonly run: (action: WindowAction) => void;
}

/** Only an owned, top-level Tauri view can attach its own system controls. */
export function useDesktopWindow(): DesktopWindow | null {
  const [desktop, setDesktop] = useState<DesktopWindow | null>(null);
  useEffect(() => {
    const invoke = tauriInvoke();
    if (!invoke || window.top !== window) return;

    let disposed = false;
    let sequence = 0;
    let resizeTimer: number | undefined;
    const run = async (action: WindowAction | "attach" | "status") => {
      const current = ++sequence;
      try {
        const result = await invoke<{ maximized: boolean } | null>("desktop_window", { action });
        if (disposed || current !== sequence || typeof result?.maximized !== "boolean") return;
        setDesktop((before) => before?.maximized === result.maximized && !before.error
          ? before
          : { maximized: result.maximized, run, error: false });
        if (action === "attach") {
          window.addEventListener("focus", sync);
          window.addEventListener("resize", resize);
        }
      } catch {
        // Older hosts and externally served pages keep their system title bar.
        if (disposed || current !== sequence || action === "attach") return;
        setDesktop((before) => before && { ...before, error: true });
      }
    };
    const sync = () => { void run("status"); };
    const resize = () => {
      window.clearTimeout(resizeTimer);
      resizeTimer = window.setTimeout(sync, 100);
    };
    void run("attach");
    return () => {
      disposed = true;
      window.clearTimeout(resizeTimer);
      window.removeEventListener("focus", sync);
      window.removeEventListener("resize", resize);
    };
  }, []);
  return desktop;
}
