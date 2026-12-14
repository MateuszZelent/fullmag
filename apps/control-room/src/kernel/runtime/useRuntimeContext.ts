"use client";

import { useSyncExternalStore } from "react";

import { useKernel } from "../KernelContext";
import {
  DEFAULT_SERVER_RUNTIME_CONTEXT,
  canUseLocalDesktopFs,
  isRemoteBackend,
  type ResolvedRuntimeContext,
} from "./runtimeContext";

const NOOP_SUBSCRIBE = () => () => undefined;
const DEFAULT_SNAPSHOT_READER = () => DEFAULT_SERVER_RUNTIME_CONTEXT;

/**
 * SSR-safe hook returning the current backend runtime context (deployment mode,
 * server capabilities, data root policy, upload limits, and auth state).
 */
export function useRuntimeContext(): ResolvedRuntimeContext {
  const kernel = useKernel();
  const controller = kernel.runtimeContext;
  return useSyncExternalStore(
    controller?.subscribe ?? NOOP_SUBSCRIBE,
    controller?.getSnapshot ?? DEFAULT_SNAPSHOT_READER,
    controller?.getServerSnapshot ?? DEFAULT_SNAPSHOT_READER,
  );
}

/**
 * Fail-closed check for whether local Tauri desktop filesystem dialogs may be
 * invoked for the current workspace connection.
 */
export function useCanUseLocalDesktopFs(): boolean {
  return canUseLocalDesktopFs(useRuntimeContext());
}

/**
 * Returns `true` when the active workspace targets a remote or non-loopback
 * Fullmag backend.
 */
export function useIsRemoteBackend(): boolean {
  return isRemoteBackend(useRuntimeContext());
}
