"use client";

import { useEffect, useState } from "react";

import { tauriInvoke } from "../persistence/ProjectDocumentController";

export type WindowAction = "minimize" | "toggle-maximize" | "close" | "start-dragging";

interface DesktopWindow {
  readonly maximized: boolean;
  readonly error: boolean;
  readonly run: (action: WindowAction) => void;
}

let desktopWindowRevealed = false;
let desktopWindowRevealPromise: Promise<void> | null = null;

function topLevelTauriInvoke() {
  if (typeof window === "undefined" || window.top !== window) return null;
  return tauriInvoke() ?? null;
}

/**
 * Forward Control Room startup milestones to the standalone Tauri desktop
 * splash window. Safe no-op outside a top-level Tauri webview or after reveal.
 */
export async function notifyDesktopStartupStage(
  stage: string,
  progress?: number,
  label?: string,
): Promise<void> {
  if (desktopWindowRevealed) return;
  const invoke = topLevelTauriInvoke();
  if (!invoke) return;
  const payload: Record<string, unknown> = {
    action: "startup_stage",
    stage,
  };
  if (progress !== undefined) payload.progress = progress;
  if (label !== undefined) payload.label = label;
  try {
    await invoke("desktop_window", payload);
  } catch {
    // Older desktop hosts and external URL windows ignore startup_stage.
  }
}

/**
 * Ask the Tauri host to reveal the hidden `"main"` window and dismiss the
 * native splash window. Idempotent one-shot guard in JS; safe no-op outside
 * a top-level Tauri webview.
 */
export async function revealDesktopWindow(): Promise<void> {
  if (desktopWindowRevealPromise) return desktopWindowRevealPromise;
  const invoke = topLevelTauriInvoke();
  if (!invoke) return;
  desktopWindowRevealed = true;
  desktopWindowRevealPromise = (async () => {
    try {
      await invoke("desktop_window", { action: "reveal" });
    } catch {
      // Older desktop hosts and external URL windows are already visible.
    }
  })();
  return desktopWindowRevealPromise;
}

/** Reset module-level one-shot reveal guard between unit tests. */
export function resetDesktopStartupHandoffForTests(): void {
  desktopWindowRevealed = false;
  desktopWindowRevealPromise = null;
}

function trackWindowState(sync: () => void) {
  let resizeTimer: number | undefined;
  const resize = () => {
    window.clearTimeout(resizeTimer);
    resizeTimer = window.setTimeout(sync, 100);
  };
  window.addEventListener("focus", sync);
  window.addEventListener("resize", resize);
  return () => {
    window.clearTimeout(resizeTimer);
    window.removeEventListener("focus", sync);
    window.removeEventListener("resize", resize);
  };
}

/** Only an owned, top-level Tauri view can attach its own system controls. */
export function useDesktopWindow(): DesktopWindow | null {
  const [desktop, setDesktop] = useState<DesktopWindow | null>(null);
  useEffect(() => {
    const invoke = tauriInvoke();
    if (!invoke || window.top !== window) return;

    let disposed = false;
    let sequence = 0;
    let stopTracking: (() => void) | undefined;
    const detach = () => {
      disposed = true;
      stopTracking?.();
      stopTracking = undefined;
    };
    const run = async (action: WindowAction | "attach" | "status") => {
      if (disposed) return;
      const current = ++sequence;
      try {
        const result = await invoke<{ maximized: boolean } | null>("desktop_window", { action });
        if (disposed || current !== sequence || typeof result?.maximized !== "boolean") return;
        setDesktop((before) => before?.maximized === result.maximized && !before.error
          ? before
          : { maximized: result.maximized, run, error: false });
        if (action === "attach") stopTracking = trackWindowState(() => { void run("status"); });
      } catch (error) {
        // Older hosts and externally served pages keep their system title bar.
        if (disposed || action === "attach") return;
        if (error && typeof error === "object" && "code" in error && error.code === "system-frame-restored") {
          detach();
          setDesktop(null);
          return;
        }
        if (current !== sequence) return;
        setDesktop((before) => before && { ...before, error: true });
      }
    };
    void run("attach");
    return detach;
  }, []);
  return desktop;
}
