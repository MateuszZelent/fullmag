"use client";

import { useCallback, useEffect, useRef, useState } from "react";

import { onDesktopReturn } from "./desktopReturn";
import { canUseLocalDesktopFs } from "@/kernel/runtime/runtimeContext";
import { useOptionalRuntimeContext } from "@/kernel/runtime/useRuntimeContext";

import {
  forgetRecentProject,
  pinRecentProject,
  readRecentIndex,
  rebuildRecentIndex,
} from "./recentIndexHost";
import type { RecentIndexState } from "./types";

export interface RecentIndexController {
  readonly state: RecentIndexState;
  /** True while a rebuild is scanning; the previous list stays on screen. */
  readonly rebuilding: boolean;
  /** Result of the last action, for an aria-live region. */
  readonly announcement: string;
  /** Re-reads the index the host already has; cheap, unlike a rebuild. */
  readonly refresh: () => Promise<void>;
  readonly rebuild: () => Promise<void>;
  readonly pin: (projectId: string, pinned: boolean) => Promise<void>;
  readonly forget: (projectId: string) => Promise<void>;
}

/**
 * Loads the host's recent index. Failures never throw into the screen; they
 * become `error` or `unavailable` states, and a failed mutation keeps the list
 * that was already showing.
 */
export function useRecentIndex(): RecentIndexController {
  const runtimeContext = useOptionalRuntimeContext();
  const desktopBlocked =
    runtimeContext !== null && !canUseLocalDesktopFs(runtimeContext);
  const [state, setState] = useState<RecentIndexState>(
    desktopBlocked ? { kind: "unavailable" } : { kind: "loading" },
  );
  const [rebuilding, setRebuilding] = useState(false);
  const [announcement, setAnnouncement] = useState("");
  const generation = useRef(0);
  const rebuildGeneration = useRef(0);
  const lastRead = useRef(0);

  const refresh = useCallback(async () => {
    if (desktopBlocked) return;
    const mine = ++generation.current;
    lastRead.current = Date.now();
    const next = await readRecentIndex();
    if (generation.current === mine) setState(next);
  }, [desktopBlocked]);

  useEffect(() => {
    if (desktopBlocked) return;
    void refresh();
    const requests = generation;
    const scans = rebuildGeneration;
    const stop = onDesktopReturn(refresh, () => lastRead.current);
    return () => {
      requests.current++;
      scans.current++;
      setRebuilding(false);
      setAnnouncement("");
      setState({ kind: "unavailable" });
      stop();
    };
  }, [desktopBlocked, refresh]);

  const rebuild = useCallback(async () => {
    if (desktopBlocked) return;
    const mine = ++generation.current;
    const scan = ++rebuildGeneration.current;
    setRebuilding(true);
    setAnnouncement("");
    const next = await rebuildRecentIndex();
    if (scan !== rebuildGeneration.current) return;
    setRebuilding(false);
    if (mine !== generation.current) return;
    setState(next);
    setAnnouncement(
      next.kind === "ready"
        ? `Index rebuilt: ${next.index.entries.length} projects.`
        : next.kind === "error"
          ? `Index rebuild failed: ${next.message}`
          : "Index rebuilt.",
    );
  }, [desktopBlocked]);

  const mutate = useCallback(async (run: () => Promise<RecentIndexState>, failure: string) => {
    if (desktopBlocked) return;
    const mine = ++generation.current;
    const next = await run();
    if (mine !== generation.current) return;
    if (next.kind === "ready" || next.kind === "empty") setState(next);
    else setAnnouncement(next.kind === "error" ? `${failure}: ${next.message}` : failure);
  }, [desktopBlocked]);

  const pin = useCallback(
    (projectId: string, pinned: boolean) =>
      mutate(() => pinRecentProject(projectId, pinned), "Could not change the pin"),
    [mutate],
  );

  const forget = useCallback(
    (projectId: string) =>
      mutate(() => forgetRecentProject(projectId), "Could not remove the project from recent"),
    [mutate],
  );

  return {
    state: desktopBlocked ? { kind: "unavailable" } : state,
    rebuilding: !desktopBlocked && rebuilding,
    announcement: desktopBlocked ? "" : rebuilding ? "Rebuilding the project index." : announcement,
    refresh, rebuild, pin, forget,
  };
}
