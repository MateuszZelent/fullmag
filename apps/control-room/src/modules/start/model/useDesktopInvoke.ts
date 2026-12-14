"use client";

import { useSyncExternalStore } from "react";

import { tauriInvoke } from "@/kernel/persistence/ProjectDocumentController";
import { useOptionalCanUseLocalDesktopFs } from "@/kernel/runtime/useRuntimeContext";

const subscribe = () => () => undefined;
const getServerSnapshot = () => null;

/**
 * Returns the Tauri IPC invoker ONLY when local desktop filesystem access is
 * explicitly permitted (`canUseLocalDesktopFs === true`). Returns `null` in
 * remote, remote-controlled, and web browser sessions.
 */
export function useDesktopInvoke() {
  const allowed = useOptionalCanUseLocalDesktopFs();
  const invoke = useSyncExternalStore(subscribe, tauriInvoke, getServerSnapshot);
  return allowed ? invoke : null;
}
